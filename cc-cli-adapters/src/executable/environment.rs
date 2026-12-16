//! 「机器当前」的环境：login shell PATH 缓存与陈旧环境自愈

use super::search_dirs::{dedupe_existing_dirs, extend_unique_dirs};
#[cfg(not(windows))]
use crate::run_with_timeout_env;
#[cfg(not(windows))]
use std::path::Path;
use std::path::PathBuf;
use std::sync::Mutex;
#[cfg(not(windows))]
use std::sync::OnceLock;
use std::time::{Duration, Instant};

/// login-shell PATH 的进程级缓存（失败也缓存空，整个进程最多阻塞一次）。
///
/// 只在 `resolve_executable` 白名单全部落空时才触发——即"本来就要报
/// not found"的路径上，最坏多等一次 shell 启动（8s 超时兜底）。
#[cfg(not(windows))]
pub(super) fn login_shell_path_dirs() -> &'static [PathBuf] {
    static CACHE: OnceLock<Vec<PathBuf>> = OnceLock::new();
    CACHE.get_or_init(read_login_shell_path_dirs)
}

/// 实打实起一次 login shell 抓 PATH（不走缓存）。
///
/// `login_shell_path_dirs` 的 OnceLock **失败也缓存空**：一次 shell 超时/rc 卡死，
/// 这条兜底就在整个进程生命周期里永久失效。常驻 daemon 需要能重试，所以把真实读取
/// 抽出来，让环境自愈路径（`fresh_environment_dirs`）能绕过负缓存。
#[cfg(not(windows))]
fn read_login_shell_path_dirs() -> Vec<PathBuf> {
    // 递归守卫：shell rc 里若有触发环境解析的钩子，此变量已置位
    if std::env::var_os("CCPANES_RESOLVING_ENVIRONMENT").is_some() {
        return Vec::new();
    }
    let shell = resolve_login_shell();
    let output = run_with_timeout_env(
        Path::new(&shell),
        &["-ilc".to_string(), "echo $PATH".to_string()],
        Duration::from_secs(8),
        // 对齐 src-tauri 的 resolve_path_from_shell：防 rc 递归 + 防 tmux 劫持
        &[
            ("CCPANES_RESOLVING_ENVIRONMENT", "1"),
            ("ZSH_TMUX_AUTOSTART", "false"),
        ],
    );
    output.as_deref().map(split_path_dirs).unwrap_or_default()
}

// ============ 陈旧环境自愈 ============

/// 两次真实环境读取之间的最小间隔。
///
/// 读一次不便宜，而解析失败往往连着来（detect_all 逐个工具试），所以限频；窗口内
/// 复用上一份快照。两个平台的代价差了两个数量级——Windows 起 reg.exe 是几十毫秒，
/// Unix 起 login shell 最坏 8s——所以 Windows 收得紧一些，让用户「装完就重试」基本
/// 能立刻自愈，Unix 放宽到一分钟防止重试风暴里反复起 shell。
#[cfg(windows)]
const ENVIRONMENT_REFRESH_INTERVAL: Duration = Duration::from_secs(10);
#[cfg(not(windows))]
const ENVIRONMENT_REFRESH_INTERVAL: Duration = Duration::from_secs(60);

struct EnvironmentSnapshot {
    dirs: Vec<PathBuf>,
    read_at: Instant,
}

static FRESH_ENVIRONMENT: Mutex<Option<EnvironmentSnapshot>> = Mutex::new(None);
/// 真实读取的闸门：同一时刻只放一个线程去起子进程，抢不到锁的调用方跳过这次自愈
/// （它本来就要报 not found，少一次自救不改变结果，只是不排队等）。
static ENVIRONMENT_REFRESH_GATE: Mutex<()> = Mutex::new(());

/// 限频窗口内的快照（过期 / 没读过则 None）。
fn cached_environment_dirs() -> Option<Vec<PathBuf>> {
    let cache = FRESH_ENVIRONMENT
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let snapshot = cache.as_ref()?;
    is_environment_snapshot_fresh(snapshot.read_at.elapsed()).then(|| snapshot.dirs.clone())
}

/// 快照是否还在限频窗口内（纯函数，便于直接断言边界）。
fn is_environment_snapshot_fresh(age: Duration) -> bool {
    age < ENVIRONMENT_REFRESH_INTERVAL
}

/// 解析全部落空时的最后一次自救：重读「机器当前」的可执行目录。
///
/// 常驻进程（daemon）的环境是它被拉起那一刻的快照——Windows 上连 PATH 注入都没有
/// （`terminal_daemon_lifecycle` 的注入块是 `cfg(not(windows))`），用户之后装的 CLI
/// 它永远看不见；而 app 进程的检测说装着，前端于是喊用户去重装一个本来就装好的 CLI
/// （重装"有效"只是因为 shim 恰好落回硬编码白名单目录）。这里让陈旧环境自愈。
///
/// 返回空 = 本轮没有新目录可用（读失败或闸门被占），调用方按原样报 not found。
pub(crate) fn fresh_environment_dirs() -> Vec<PathBuf> {
    if let Some(dirs) = cached_environment_dirs() {
        return dirs;
    }
    // login shell / reg.exe 可能阻塞数秒：同一时刻只放一个线程去读。抢不到锁的直接
    // 放弃这次自愈——它本来就要报 not found，排队等只会把失败提示拖慢。
    let Ok(_gate) = ENVIRONMENT_REFRESH_GATE.try_lock() else {
        return Vec::new();
    };
    // 抢锁期间别的线程可能刚刷新完，复查一次免得白起一个子进程。
    if let Some(dirs) = cached_environment_dirs() {
        return dirs;
    }
    let dirs = read_machine_environment_dirs();
    let mut cache = FRESH_ENVIRONMENT
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    *cache = Some(EnvironmentSnapshot {
        dirs: dirs.clone(),
        read_at: Instant::now(),
    });
    dirs
}

/// 读「机器当前」的可执行目录：Windows 走注册表，Unix 走 login shell + cached_path。
#[cfg(windows)]
fn read_machine_environment_dirs() -> Vec<PathBuf> {
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};

    let mut dirs = Vec::new();
    // 机器级在前、用户级在后，与 Windows 自己拼 PATH 的顺序一致。
    for (root, subkey) in [
        (
            HKEY_LOCAL_MACHINE,
            r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment",
        ),
        (HKEY_CURRENT_USER, "Environment"),
    ] {
        if let Some(value) = read_registry_string(root, subkey, "Path") {
            extend_unique_dirs(
                &mut dirs,
                std::env::split_paths(&expand_registry_variables(&value)),
            );
        }
    }
    dedupe_existing_dirs(dirs)
}

#[cfg(not(windows))]
fn read_machine_environment_dirs() -> Vec<PathBuf> {
    // OnceLock 那份已经读到东西的话，重读只是白等一次 shell 启动（最坏 8s）；
    // 只有它是空的（首读失败被负缓存）才值得再试一次。
    let mut dirs = if login_shell_path_dirs().is_empty() {
        read_login_shell_path_dirs()
    } else {
        login_shell_path_dirs().to_vec()
    };
    if let Some(home) = dirs::home_dir() {
        // cached_path 由 app 后台刷新，daemon 起跑后可能被写过更新的一份。
        for app_dir in [".cc-panes", ".cc-panes-dev"] {
            if let Ok(value) = std::fs::read_to_string(home.join(app_dir).join("cached_path")) {
                extend_unique_dirs(&mut dirs, std::env::split_paths(value.trim()));
            }
        }
    }
    dedupe_existing_dirs(dirs)
}

/// 读注册表里的字符串值（Win32 API，不起子进程）。
///
/// **不能用 `reg query`**：它的 stdout 是 OEM 代码页（中文 Windows = GBK），PATH 里只要
/// 有一个非 ASCII 目录（`D:\微信小程序\...` 这种），`read_to_string` 就整体失败、自愈
/// 拿到空——真机实测就是这么炸的。注册表 API 直接给 UTF-16，无损，也省掉一次进程启动。
#[cfg(windows)]
fn read_registry_string(
    root: windows::Win32::System::Registry::HKEY,
    subkey: &str,
    value_name: &str,
) -> Option<String> {
    use windows::core::PCWSTR;
    use windows::Win32::System::Registry::{RegCloseKey, RegOpenKeyExW, HKEY, KEY_READ};

    let subkey_wide: Vec<u16> = subkey.encode_utf16().chain(std::iter::once(0)).collect();
    let name_wide: Vec<u16> = value_name
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();

    let mut key = HKEY(std::ptr::null_mut());
    // SAFETY: subkey_wide 是以 NUL 结尾的宽字符串，&mut key 是合法输出指针。
    let opened = unsafe {
        RegOpenKeyExW(root, PCWSTR(subkey_wide.as_ptr()), None, KEY_READ, &mut key).is_ok()
    };
    if !opened {
        return None;
    }

    let value = read_registry_key_string(key, PCWSTR(name_wide.as_ptr()));
    // SAFETY: key 由上面成功打开且此后不再使用，这里关闭一次。
    unsafe {
        let _ = RegCloseKey(key);
    }
    value
}

/// 读一个已打开键下的字符串值；只接受 REG_SZ / REG_EXPAND_SZ，空值视为没有。
#[cfg(windows)]
fn read_registry_key_string(
    key: windows::Win32::System::Registry::HKEY,
    name: windows::core::PCWSTR,
) -> Option<String> {
    use windows::Win32::System::Registry::{
        RegQueryValueExW, REG_EXPAND_SZ, REG_SZ, REG_VALUE_TYPE,
    };

    let mut kind = REG_VALUE_TYPE::default();
    let mut byte_len = 0_u32;
    // SAFETY: 第一次调用只问长度，lpdata 传 None。
    let sized =
        unsafe { RegQueryValueExW(key, name, None, Some(&mut kind), None, Some(&mut byte_len)) };
    if sized.is_err() || (kind != REG_SZ && kind != REG_EXPAND_SZ) || byte_len == 0 {
        return None;
    }

    // 按 u16 分配：既满足 API 的字节长度语义，又天然保证 UTF-16 的 2 字节对齐。
    let capacity = byte_len as usize / 2 + 1;
    let mut buffer: Vec<u16> = vec![0_u16; capacity];
    // SAFETY: buffer 提供 capacity*2 ≥ byte_len 个可写字节，且存活到调用返回。
    let filled = unsafe {
        RegQueryValueExW(
            key,
            name,
            None,
            Some(&mut kind),
            Some(buffer.as_mut_ptr().cast::<u8>()),
            Some(&mut byte_len),
        )
        .is_ok()
    };
    if !filled {
        return None;
    }

    let filled = (byte_len as usize / 2).min(capacity);
    let mut text = String::from_utf16_lossy(&buffer[..filled]);
    while text.ends_with('\0') {
        text.pop();
    }
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_string())
}

/// 展开 REG_EXPAND_SZ 里的 `%VAR%`。
///
/// 取不到的变量原样留着——后面的 `dedupe_existing_dirs` 会把不存在的目录过滤掉，
/// 比在这里静默吞掉更容易追查。落单的 `%`（含 `%%` 转义）原样带过。
#[cfg_attr(not(windows), allow(dead_code))]
fn expand_registry_variables(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(open) = rest.find('%') {
        let after_open = &rest[open + 1..];
        match after_open.find('%') {
            Some(close) if close > 0 => {
                let name = &after_open[..close];
                out.push_str(&rest[..open]);
                match std::env::var(name) {
                    Ok(value) => out.push_str(&value),
                    Err(_) => {
                        out.push('%');
                        out.push_str(name);
                        out.push('%');
                    }
                }
                rest = &after_open[close + 1..];
            }
            _ => {
                out.push_str(&rest[..=open]);
                rest = &rest[open + 1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// 从 shell 输出中提取 PATH 目录列表。
///
/// login shell 可能往 stdout 打招呼语/会话恢复提示（实战教训见 src-tauri
/// 的 `sanitize_path_output`），取**最后一个**含路径分隔的非空行再拆分。
#[cfg_attr(windows, allow(dead_code))] // 生产调用方在 cfg(not(windows)) 的兜底链路里
fn split_path_dirs(raw: &str) -> Vec<PathBuf> {
    let line = raw
        .lines()
        .rev()
        .map(str::trim)
        .find(|line| !line.is_empty() && line.contains('/'))
        .unwrap_or("");
    let mut dirs: Vec<PathBuf> = Vec::new();
    for entry in line.split(':') {
        if entry.is_empty() {
            continue;
        }
        let dir = PathBuf::from(entry);
        if !dirs.iter().any(|existing| existing == &dir) {
            dirs.push(dir);
        }
    }
    dirs
}

/// login shell 解析：`$SHELL` 非空用之，缺失时按平台回落。
///
/// macOS 10.15+ 默认 shell 是 zsh——回落 `/bin/sh` 的话 `-ilc` 不读
/// `~/.zprofile`/`~/.zshrc`，PATH 抓取等于白跑。
pub fn resolve_login_shell() -> String {
    login_shell_from(std::env::var("SHELL").ok().as_deref())
}

fn login_shell_from(env_shell: Option<&str>) -> String {
    if let Some(shell) = env_shell {
        if !shell.trim().is_empty() {
            return shell.to_string();
        }
    }
    #[cfg(target_os = "macos")]
    {
        if Path::new("/bin/zsh").exists() {
            return "/bin/zsh".to_string();
        }
    }
    "/bin/sh".to_string()
}

#[cfg(test)]
#[path = "environment_tests.rs"]
mod tests;
