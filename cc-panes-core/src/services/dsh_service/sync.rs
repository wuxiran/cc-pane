//! 托管 home（`<data>/dsh-home`）与用户 dsh home（`$DSH_HOME` / `~/.dsh`）的双向同步。
//!
//! 每一项按磁盘格式各取一条规则（实测依据见 docs/91 §12.3）：
//!
//! | 项 | 规则 |
//! |----|------|
//! | `.credentials.yaml` | 按 `refs.<名>` / `records.<键>` **逐键三方合并**（基线 = 上次同步时的值哈希），只改动的一边胜；两边都改 → 文件 mtime 新者胜；删除会传播。`client-connection/*` 记录是每个 home 自己的浏览器会话密钥，不同步。写入持 dsh 同款 `<file>.lock` |
//! | 各 profile 的 `package.json` | 语义比较（去掉 hooks 桥依赖、相对 `link:`/`file:` 改绝对）后三方合并；首次关联两边都有插件 → **取并集**。目标侧先写依赖、`dsh plugin --profile <p> install` 重建 `node_modules`，成功后再写 bundle 列表（HMR 只在 bundle 列表变化时重组，此时包已就位）。`pnpm-lock.yaml` 与 `node_modules` **不复制**：pnpm 在其中记录的是相对 profile 目录的路径（实测 `link:../../../bundle`），换个深度就失效 |
//! | profile 的 `cordis.patch.yml` / `pnpm-workspace.yaml` / `compatibility.json`、home 的 `cordis.patch.yml` / `.env`、`skills/**`（跳过 `.system`） | 逐文件三方合并，规则同上；首次关联两边内容不同 → 用户侧胜 |
//! | `sessions/<cwd>/<id>/` | 会话日志只追加：整个会话目录按最新 mtime 新者胜（复制时保留 mtime，相等即视为已同步）。任一侧的 `session.lock` 正被持有（POSIX `flock`，dsh 的写租约）→ 本轮跳过 |
//! | `attachments/**` | 内容寻址、只增不改：两边互补缺失的文件 |
//!
//! **不同步**：`storages/`（`storage-json` 单写者状态 + 可重建缓存，覆盖它会与运行中的
//! 写者互相抹数据）、`node_modules`、`pnpm-lock.yaml`、`.plugin-manager/`、`cordis.yml`
//! （每次启动重写）、`.anonymous-user-id`、`desktop` profile（Electron 专管）、
//! `ccpanes-*` profile（CC-Panes 派生的，见 `acp`）。CC-Panes 的启动注入全在
//! `<data>/dsh-overlay/`，本来就不在任何一个 home 里。

use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};
use tracing::{info, warn};

/// hooks 桥需要的包（见 `mod.rs`）。它们只是托管 home 自己的依赖，**两边各管各的**：
/// 比较与同步 `package.json` 时一律剔除，免得 CC-Panes 的注入被带进用户的 profile。
pub(crate) const HOOK_BRIDGE_PACKAGES: &[&str] = &[
    "@deepseek-ai/dsh-hooks-claude-code",
    "@deepseek-ai/dsh-hook-protocol",
];

/// 基线文件（`<data>/dsh-sync-baseline.json`）：每项上次同步完成时的内容哈希。
const BASELINE_FILE: &str = "dsh-sync-baseline.json";

/// 等别人释放 `<file>.lock` 的上限。dsh 自己的写操作都是毫秒级。
const LOCK_WAIT: Duration = Duration::from_secs(5);

/// 两个 mtime 之差在此以内视为相等（有的文件系统只存到秒）。
const MTIME_SLACK: Duration = Duration::from_secs(1);

// ========== 基础 IO ==========

/// 原子写：同目录临时文件 + rename，读者看不到半个文件。
pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    write_atomic_with_mtime(path, bytes, None)
}

fn write_atomic_with_mtime(
    path: &Path,
    bytes: &[u8],
    mtime: Option<SystemTime>,
) -> Result<(), String> {
    let dir = path
        .parent()
        .ok_or_else(|| format!("{} has no parent", path.display()))?;
    std::fs::create_dir_all(dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let tmp = dir.join(format!(".{name}.ccpanes-{}.tmp", std::process::id()));
    let result = (|| {
        let mut file = std::fs::File::create(&tmp).map_err(|e| e.to_string())?;
        file.write_all(bytes).map_err(|e| e.to_string())?;
        if let Some(mtime) = mtime {
            file.set_modified(mtime).map_err(|e| e.to_string())?;
        }
        file.sync_all().map_err(|e| e.to_string())?;
        drop(file);
        std::fs::rename(&tmp, path).map_err(|e| e.to_string())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result.map_err(|e| format!("write {}: {e}", path.display()))
}

/// 复制一个文件并保留 mtime——「mtime 相等」因此能当作「已同步」的判据。
fn copy_preserving_mtime(src: &Path, dst: &Path) -> Result<(), String> {
    let bytes = std::fs::read(src).map_err(|e| format!("read {}: {e}", src.display()))?;
    let mtime = mtime_of(src);
    write_atomic_with_mtime(dst, &bytes, mtime)
}

fn mtime_of(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// dsh 的跨进程写锁：`wx` 创建的 `<file>.lock` 兄弟文件，内容是 `<pid>\n`
/// （`@deepseek-ai/dsh-atomic-write`）。我们写用户的凭据与 profile 清单时持同一把锁，
/// 与用户正在跑的 dsh（模型页存 key、插件管理器改清单）互斥。
pub(crate) struct FileLock {
    path: PathBuf,
}

impl FileLock {
    pub(crate) fn acquire(target: &Path) -> Result<Self, String> {
        let mut lock = target.as_os_str().to_owned();
        lock.push(".lock");
        let path = PathBuf::from(lock);
        let deadline = std::time::Instant::now() + LOCK_WAIT;
        loop {
            match std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)
            {
                Ok(mut file) => {
                    let _ = writeln!(file, "{}", std::process::id());
                    return Ok(Self { path });
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                    if holder_exited(&path) {
                        let _ = std::fs::remove_file(&path);
                        continue;
                    }
                    if std::time::Instant::now() >= deadline {
                        return Err(format!("{} is held by another writer", path.display()));
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
                Err(error) => return Err(format!("lock {}: {error}", path.display())),
            }
        }
    }
}

impl Drop for FileLock {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// 锁记录的持有者是否已确定退出（与 dsh 同口径：只认 `<pid>\n`，探测 ESRCH）。
fn holder_exited(lock: &Path) -> bool {
    let Ok(record) = std::fs::read_to_string(lock) else {
        return false;
    };
    let Some(pid) = record
        .strip_suffix('\n')
        .and_then(|raw| raw.parse::<i32>().ok())
    else {
        return false;
    };
    if pid <= 0 || pid as u32 == std::process::id() {
        return false;
    }
    !process_alive(pid as u32)
}

/// 进程是否还在。Unix 发 0 号信号；Windows 打开进程句柄看退出码。
///
/// 判不清时一律当作还在（权限不足等）：误判「还在」的代价是多等一会儿，
/// 误判「已退出」会抢走别人正持有的锁。
pub(crate) fn process_alive(pid: u32) -> bool {
    #[cfg(unix)]
    {
        // SAFETY: kill(pid, 0) 只做存在性探测，不投递信号。
        let rc = unsafe { libc::kill(pid as libc::pid_t, 0) };
        rc == 0 || std::io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
    }
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::{CloseHandle, ERROR_INVALID_PARAMETER};
        use windows::Win32::System::Threading::{
            GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
        };
        /// `GetExitCodeProcess` 对仍在运行的进程返回的 STILL_ACTIVE (259)。
        const STILL_ACTIVE: u32 = 259;
        // SAFETY: 只查询、不修改目标进程；句柄在本块内关闭。
        unsafe {
            match OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) {
                Ok(handle) => {
                    let mut code = 0u32;
                    let queried = GetExitCodeProcess(handle, &mut code).is_ok();
                    let _ = CloseHandle(handle);
                    !queried || code == STILL_ACTIVE
                }
                // 不存在的 pid 报 ERROR_INVALID_PARAMETER；其余（如拒绝访问）说明它在。
                Err(error) => error.code() != ERROR_INVALID_PARAMETER.to_hresult(),
            }
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = pid;
        true
    }
}

// ========== 基线与三方判定 ==========

/// 每项上次同步完成时的内容哈希。没有基线的项（首次关联）走各自的「首次」规则。
#[derive(Debug, Default, Clone, serde::Serialize, serde::Deserialize)]
pub(crate) struct Baseline {
    #[serde(default)]
    items: BTreeMap<String, String>,
}

impl Baseline {
    pub(crate) fn load(data_dir: &Path) -> Self {
        std::fs::read_to_string(data_dir.join(BASELINE_FILE))
            .ok()
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default()
    }

    pub(crate) fn save(&self, data_dir: &Path) -> Result<(), String> {
        let raw = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        write_atomic(&data_dir.join(BASELINE_FILE), raw.as_bytes())
    }

    fn get(&self, key: &str) -> Option<&str> {
        self.items.get(key).map(String::as_str)
    }

    pub(crate) fn set(&mut self, key: String, hash: Option<String>) {
        match hash {
            Some(hash) => {
                self.items.insert(key, hash);
            }
            None => {
                self.items.remove(&key);
            }
        }
    }
}

/// 一项在两边的状态比较后该做什么。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Action {
    Nothing,
    ToUser,
    ToManaged,
    DeleteInUser,
    DeleteInManaged,
    /// 首次关联两边都有且不同、该项要求合并（清单）
    Merge,
}

/// 首次关联（无基线）两边都有且不同时怎么办。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FirstContact {
    UserWins,
    Merge,
}

/// 三方判定。`m`/`u` 是两边当前哈希（None = 不存在），`base` 是基线。
///
/// - 只有一边相对基线变了 → 那边胜（包括删除：一边删了、另一边仍是基线值 → 删）；
/// - 两边都变了 → mtime 新者胜（相等按用户侧），记一笔冲突；
/// - 无基线、两边都有且不同 → 按 `first` 处理。
fn decide(
    base: Option<&str>,
    m: Option<&str>,
    u: Option<&str>,
    managed_newer: bool,
    first: FirstContact,
) -> (Action, bool) {
    match (m, u) {
        (None, None) => (Action::Nothing, false),
        (Some(m), Some(u)) if m == u => (Action::Nothing, false),
        (Some(m), None) => {
            if base == Some(m) {
                (Action::DeleteInManaged, false)
            } else {
                (Action::ToUser, false)
            }
        }
        (None, Some(u)) => {
            if base == Some(u) {
                (Action::DeleteInUser, false)
            } else {
                (Action::ToManaged, false)
            }
        }
        (Some(m), Some(u)) => {
            if base == Some(m) {
                (Action::ToManaged, false)
            } else if base == Some(u) {
                (Action::ToUser, false)
            } else if base.is_none() {
                match first {
                    FirstContact::UserWins => (Action::ToManaged, false),
                    FirstContact::Merge => (Action::Merge, false),
                }
            } else if managed_newer {
                (Action::ToUser, true)
            } else {
                (Action::ToManaged, true)
            }
        }
    }
}

fn newer(a: Option<SystemTime>, b: Option<SystemTime>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => a > b + MTIME_SLACK,
        (Some(_), None) => true,
        _ => false,
    }
}

// ========== 报告 ==========

/// 某个 profile 清单需要在某一侧落地（依赖 → install → bundle 列表）。
#[derive(Debug, Clone)]
pub(crate) struct ManifestUpdate {
    pub home: PathBuf,
    pub profile: String,
    pub manifest: Value,
    /// 成功后写进基线的键与值。
    pub baseline_key: String,
    pub baseline_hash: String,
}

#[derive(Debug, Default)]
pub(crate) struct SyncReport {
    pub changes: Vec<String>,
    pub conflicts: Vec<String>,
    pub skipped_live: Vec<String>,
    pub errors: Vec<String>,
    pub manifests: Vec<ManifestUpdate>,
}

#[derive(Clone, Copy)]
enum Side {
    Managed,
    User,
}

impl Side {
    fn label(self) -> &'static str {
        match self {
            Side::Managed => "managed",
            Side::User => "user",
        }
    }
}

// ========== 入口 ==========

/// 同步一轮。清单的落地（要跑 pnpm）交给调用方，见 [`apply_manifest`]。
pub(crate) fn sync_homes(managed: &Path, user: &Path, baseline: &mut Baseline) -> SyncReport {
    let mut report = SyncReport::default();
    if !user.is_dir() {
        report
            .errors
            .push(format!("user dsh home {} is gone", user.display()));
        return report;
    }
    let _ = std::fs::create_dir_all(managed);

    sync_credentials(managed, user, baseline, &mut report);
    for name in [".env", "cordis.patch.yml"] {
        sync_file(managed, user, Path::new(name), baseline, &mut report);
    }
    for rel in union_files(&managed.join("skills"), &user.join("skills"), true) {
        sync_file(
            managed,
            user,
            &Path::new("skills").join(rel),
            baseline,
            &mut report,
        );
    }
    for profile in syncable_profiles(managed, user) {
        let dir = Path::new("profiles").join(&profile);
        for name in [
            "cordis.patch.yml",
            "pnpm-workspace.yaml",
            "compatibility.json",
        ] {
            sync_file(managed, user, &dir.join(name), baseline, &mut report);
        }
        sync_manifest(managed, user, &profile, baseline, &mut report);
    }
    sync_sessions(managed, user, &mut report);
    fill_missing(
        &managed.join("attachments"),
        &user.join("attachments"),
        &mut report,
    );

    for change in &report.changes {
        info!(change = %change, "dsh home sync");
    }
    for conflict in &report.conflicts {
        warn!(conflict = %conflict, "dsh home sync conflict resolved by newer mtime");
    }
    report
}

/// 两边 `profiles/` 下应同步的 profile 名（并集）。
fn syncable_profiles(managed: &Path, user: &Path) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    for home in [managed, user] {
        let Ok(entries) = std::fs::read_dir(home.join("profiles")) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let excluded = name.starts_with('.')
                || name.eq_ignore_ascii_case("desktop")
                || name.starts_with("ccpanes-");
            if !excluded && entry.path().is_dir() {
                names.insert(name);
            }
        }
    }
    names
}

// ========== 普通文件 ==========

fn sync_file(
    managed: &Path,
    user: &Path,
    rel: &Path,
    baseline: &mut Baseline,
    report: &mut SyncReport,
) {
    let key = format!("file:{}", rel.to_string_lossy().replace('\\', "/"));
    let (m_path, u_path) = (managed.join(rel), user.join(rel));
    let m = std::fs::read(&m_path).ok().map(|b| sha256_hex(&b));
    let u = std::fs::read(&u_path).ok().map(|b| sha256_hex(&b));
    let (action, conflict) = decide(
        baseline.get(&key),
        m.as_deref(),
        u.as_deref(),
        newer(mtime_of(&m_path), mtime_of(&u_path)),
        FirstContact::UserWins,
    );
    let result = match action {
        Action::Nothing => Ok(m.clone()),
        Action::ToUser => copy_preserving_mtime(&m_path, &u_path).map(|_| m.clone()),
        Action::ToManaged | Action::Merge => {
            copy_preserving_mtime(&u_path, &m_path).map(|_| u.clone())
        }
        Action::DeleteInUser => std::fs::remove_file(&u_path)
            .map(|_| None)
            .map_err(|e| e.to_string()),
        Action::DeleteInManaged => std::fs::remove_file(&m_path)
            .map(|_| None)
            .map_err(|e| e.to_string()),
    };
    match result {
        Ok(hash) => {
            if action != Action::Nothing {
                report.changes.push(format!("{action:?} {key}"));
            }
            if conflict {
                report.conflicts.push(key.clone());
            }
            baseline.set(key, hash);
        }
        Err(error) => report.errors.push(format!("{key}: {error}")),
    }
}

/// 两棵目录下所有普通文件的相对路径（并集）。`skip_system` 跳过顶层 `.system`
/// （dsh 自带 skill 的落点，归安装所有）。
fn union_files(a: &Path, b: &Path, skip_system: bool) -> BTreeSet<PathBuf> {
    let mut out = BTreeSet::new();
    for root in [a, b] {
        collect_files(root, root, skip_system, &mut out);
    }
    out
}

fn collect_files(root: &Path, dir: &Path, skip_system: bool, out: &mut BTreeSet<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if skip_system && dir == root && entry.file_name() == ".system" {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        // 我们自己的临时文件与 dsh 的锁文件都不是内容。
        if name.ends_with(".lock") || name.contains(".ccpanes-") {
            continue;
        }
        if kind.is_dir() {
            collect_files(root, &path, skip_system, out);
        } else if kind.is_file() {
            if let Ok(rel) = path.strip_prefix(root) {
                out.insert(rel.to_path_buf());
            }
        }
    }
}

/// 内容寻址目录：两边互补缺失的文件，不覆盖已有的。
fn fill_missing(managed: &Path, user: &Path, report: &mut SyncReport) {
    for rel in union_files(managed, user, false) {
        let (m, u) = (managed.join(&rel), user.join(&rel));
        let (src, dst) = match (m.is_file(), u.is_file()) {
            (true, false) => (m, u),
            (false, true) => (u, m),
            _ => continue,
        };
        match copy_preserving_mtime(&src, &dst) {
            Ok(()) => report.changes.push(format!("attachment {}", rel.display())),
            Err(error) => report.errors.push(error),
        }
    }
}

// ========== 凭据 ==========

/// 不同步的记录：每个 home 自己的浏览器会话签名密钥（web 首次启动生成）。
fn credential_record_is_local(key: &str) -> bool {
    key.starts_with("client-connection/")
}

fn read_yaml_mapping(path: &Path) -> Option<serde_yaml::Mapping> {
    let raw = std::fs::read_to_string(path).ok()?;
    match serde_yaml::from_str::<serde_yaml::Value>(&raw) {
        Ok(serde_yaml::Value::Mapping(map)) => Some(map),
        Ok(_) => Some(serde_yaml::Mapping::new()),
        Err(error) => {
            warn!(path = %path.display(), %error, "unparseable dsh credentials; skipping sync");
            None
        }
    }
}

fn section(doc: &serde_yaml::Mapping, name: &str) -> BTreeMap<String, serde_yaml::Value> {
    doc.get(name)
        .and_then(serde_yaml::Value::as_mapping)
        .map(|map| {
            map.iter()
                .filter_map(|(k, v)| Some((k.as_str()?.to_string(), v.clone())))
                .collect()
        })
        .unwrap_or_default()
}

fn yaml_hash(value: &serde_yaml::Value) -> String {
    sha256_hex(serde_yaml::to_string(value).unwrap_or_default().as_bytes())
}

fn sync_credentials(managed: &Path, user: &Path, baseline: &mut Baseline, report: &mut SyncReport) {
    let (m_path, u_path) = (
        managed.join(".credentials.yaml"),
        user.join(".credentials.yaml"),
    );
    if !m_path.exists() && !u_path.exists() {
        return;
    }
    // 先持锁再读：读-改-写整段与用户那边的 dsh 互斥。
    let (m_lock, u_lock) = match (FileLock::acquire(&m_path), FileLock::acquire(&u_path)) {
        (Ok(m), Ok(u)) => (m, u),
        (Err(e), _) | (_, Err(e)) => {
            report.errors.push(format!("credentials: {e}"));
            return;
        }
    };
    let (Some(mut m_doc), Some(mut u_doc)) = (
        if m_path.exists() {
            read_yaml_mapping(&m_path)
        } else {
            Some(serde_yaml::Mapping::new())
        },
        if u_path.exists() {
            read_yaml_mapping(&u_path)
        } else {
            Some(serde_yaml::Mapping::new())
        },
    ) else {
        report.errors.push("credentials: unparseable".into());
        return;
    };
    let managed_newer = newer(mtime_of(&m_path), mtime_of(&u_path));
    let (mut m_changed, mut u_changed) = (false, false);

    for section_name in ["refs", "records"] {
        let mut m_sec = section(&m_doc, section_name);
        let mut u_sec = section(&u_doc, section_name);
        let keys: BTreeSet<String> = m_sec.keys().chain(u_sec.keys()).cloned().collect();
        for key in keys {
            if section_name == "records" && credential_record_is_local(&key) {
                continue;
            }
            let base_key = format!("cred:{section_name}:{key}");
            let m = m_sec.get(&key).map(yaml_hash);
            let u = u_sec.get(&key).map(yaml_hash);
            let (action, conflict) = decide(
                baseline.get(&base_key),
                m.as_deref(),
                u.as_deref(),
                managed_newer,
                FirstContact::UserWins,
            );
            let result = match action {
                Action::Nothing => m,
                Action::ToUser => {
                    u_sec.insert(key.clone(), m_sec[&key].clone());
                    u_changed = true;
                    m
                }
                Action::ToManaged | Action::Merge => {
                    m_sec.insert(key.clone(), u_sec[&key].clone());
                    m_changed = true;
                    u
                }
                Action::DeleteInUser => {
                    u_sec.remove(&key);
                    u_changed = true;
                    None
                }
                Action::DeleteInManaged => {
                    m_sec.remove(&key);
                    m_changed = true;
                    None
                }
            };
            if action != Action::Nothing {
                // 只记键名，绝不记值。
                report
                    .changes
                    .push(format!("{action:?} credentials {section_name}.{key}"));
            }
            if conflict {
                report.conflicts.push(base_key.clone());
            }
            baseline.set(base_key, result);
        }
        put_section(&mut m_doc, section_name, m_sec);
        put_section(&mut u_doc, section_name, u_sec);
    }

    for (changed, path, doc) in [
        (m_changed, &m_path, &mut m_doc),
        (u_changed, &u_path, &mut u_doc),
    ] {
        if !changed {
            continue;
        }
        doc.entry("version".into()).or_insert(1.into());
        let rendered = serde_yaml::to_string(&serde_yaml::Value::Mapping(doc.clone()))
            .map_err(|e| e.to_string())
            .and_then(|text| write_atomic(path, text.as_bytes()));
        if let Err(error) = rendered {
            report.errors.push(format!("credentials: {error}"));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
        }
    }
    drop((m_lock, u_lock));
}

fn put_section(
    doc: &mut serde_yaml::Mapping,
    name: &str,
    entries: BTreeMap<String, serde_yaml::Value>,
) {
    // 保留本侧不同步的条目（`client-connection/*`）：它们本来就在 entries 里没被动过。
    if entries.is_empty() && !doc.contains_key(name) {
        return;
    }
    let map: serde_yaml::Mapping = entries
        .into_iter()
        .map(|(k, v)| (serde_yaml::Value::String(k), v))
        .collect();
    doc.insert(name.into(), serde_yaml::Value::Mapping(map));
}

// ========== profile 清单 ==========

fn read_manifest(home: &Path, profile: &str) -> Option<Value> {
    let raw =
        std::fs::read_to_string(home.join("profiles").join(profile).join("package.json")).ok()?;
    serde_json::from_str(&raw).ok()
}

/// 比较用的规范形：剔除 hooks 桥依赖，相对 `link:`/`file:` 改成绝对路径。
pub(crate) fn normalize_manifest(manifest: &Value, profile_dir: &Path) -> Value {
    let mut out = manifest.clone();
    if let Some(deps) = out.get_mut("dependencies").and_then(Value::as_object_mut) {
        for package in HOOK_BRIDGE_PACKAGES {
            deps.remove(*package);
        }
        for spec in deps.values_mut() {
            if let Some(text) = spec.as_str() {
                *spec = Value::String(absolutize_spec(text, profile_dir));
            }
        }
    }
    out
}

fn absolutize_spec(spec: &str, profile_dir: &Path) -> String {
    for scheme in ["link:", "file:"] {
        if let Some(rest) = spec.strip_prefix(scheme) {
            let path = Path::new(rest);
            if path.is_relative() && !rest.starts_with('~') {
                let joined = profile_dir.join(path);
                let resolved = std::fs::canonicalize(&joined).unwrap_or(joined);
                return format!("{scheme}{}", resolved.to_string_lossy());
            }
        }
    }
    spec.to_string()
}

fn manifest_hash(normalized: &Value) -> String {
    sha256_hex(
        serde_json::to_string(normalized)
            .unwrap_or_default()
            .as_bytes(),
    )
}

/// 首次关联两边都装了插件：依赖取并集（同名用户侧赢），bundle 列表按用户顺序、
/// 托管侧多出的追加在后。
fn merge_manifests(managed: &Value, user: &Value) -> Value {
    let mut out = user.clone();
    if let (Some(m), Some(deps)) = (
        managed.get("dependencies").and_then(Value::as_object),
        out.as_object_mut().map(|o| {
            o.entry("dependencies")
                .or_insert_with(|| Value::Object(Default::default()))
        }),
    ) {
        if let Some(deps) = deps.as_object_mut() {
            for (name, spec) in m {
                deps.entry(name.clone()).or_insert_with(|| spec.clone());
            }
        }
    }
    let m_bundles = bundles_of(managed);
    let mut bundles = bundles_of(user);
    for bundle in m_bundles {
        if !bundles.contains(&bundle) {
            bundles.push(bundle);
        }
    }
    set_bundles(&mut out, &bundles);
    out
}

pub(crate) fn bundles_of(manifest: &Value) -> Vec<String> {
    manifest
        .pointer("/dsh/profile/bundles")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(|b| b.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

pub(crate) fn set_bundles(manifest: &mut Value, bundles: &[String]) {
    if !manifest.is_object() {
        *manifest = Value::Object(Default::default());
    }
    let root = manifest.as_object_mut().expect("object");
    let dsh = root
        .entry("dsh")
        .or_insert_with(|| Value::Object(Default::default()));
    if !dsh.is_object() {
        *dsh = Value::Object(Default::default());
    }
    let profile = dsh
        .as_object_mut()
        .expect("object")
        .entry("profile")
        .or_insert_with(|| Value::Object(Default::default()));
    if !profile.is_object() {
        *profile = Value::Object(Default::default());
    }
    profile.as_object_mut().expect("object").insert(
        "bundles".into(),
        Value::Array(bundles.iter().cloned().map(Value::String).collect()),
    );
}

/// 目标侧最终清单：源侧的规范形 + 目标侧自己的 hooks 桥依赖（两边各管各的）。
fn target_manifest(source_normalized: &Value, target_raw: Option<&Value>) -> Value {
    let mut out = source_normalized.clone();
    let own_bridge: Vec<(String, Value)> = target_raw
        .and_then(|raw| raw.get("dependencies"))
        .and_then(Value::as_object)
        .map(|deps| {
            HOOK_BRIDGE_PACKAGES
                .iter()
                .filter_map(|p| deps.get(*p).map(|v| (p.to_string(), v.clone())))
                .collect()
        })
        .unwrap_or_default();
    if !own_bridge.is_empty() {
        if let Some(root) = out.as_object_mut() {
            let deps = root
                .entry("dependencies")
                .or_insert_with(|| Value::Object(Default::default()));
            if let Some(deps) = deps.as_object_mut() {
                deps.extend(own_bridge);
            }
        }
    }
    out
}

fn sync_manifest(
    managed: &Path,
    user: &Path,
    profile: &str,
    baseline: &mut Baseline,
    report: &mut SyncReport,
) {
    let key = format!("manifest:{profile}");
    let m_dir = managed.join("profiles").join(profile);
    let u_dir = user.join("profiles").join(profile);
    let m_raw = read_manifest(managed, profile);
    let u_raw = read_manifest(user, profile);
    let m_norm = m_raw.as_ref().map(|v| normalize_manifest(v, &m_dir));
    let u_norm = u_raw.as_ref().map(|v| normalize_manifest(v, &u_dir));
    let m = m_norm.as_ref().map(manifest_hash);
    let u = u_norm.as_ref().map(manifest_hash);
    let (action, conflict) = decide(
        baseline.get(&key),
        m.as_deref(),
        u.as_deref(),
        newer(
            mtime_of(&m_dir.join("package.json")),
            mtime_of(&u_dir.join("package.json")),
        ),
        FirstContact::Merge,
    );
    if conflict {
        report.conflicts.push(key.clone());
    }
    let push = |report: &mut SyncReport, home: &Path, manifest: Value, hash: &str| {
        report.manifests.push(ManifestUpdate {
            home: home.to_path_buf(),
            profile: profile.to_string(),
            manifest,
            baseline_key: key.clone(),
            baseline_hash: hash.to_string(),
        });
    };
    match action {
        Action::Nothing => baseline.set(key.clone(), m),
        Action::ToUser => {
            let manifest = target_manifest(m_norm.as_ref().expect("managed"), u_raw.as_ref());
            push(report, user, manifest, m.as_deref().unwrap_or_default());
        }
        Action::ToManaged => {
            let manifest = target_manifest(u_norm.as_ref().expect("user"), m_raw.as_ref());
            push(report, managed, manifest, u.as_deref().unwrap_or_default());
        }
        Action::Merge => {
            let merged = merge_manifests(
                m_norm.as_ref().expect("managed"),
                u_norm.as_ref().expect("user"),
            );
            let hash = manifest_hash(&merged);
            if Some(hash.as_str()) != m.as_deref() {
                push(
                    report,
                    managed,
                    target_manifest(&merged, m_raw.as_ref()),
                    &hash,
                );
            }
            if Some(hash.as_str()) != u.as_deref() {
                push(
                    report,
                    user,
                    target_manifest(&merged, u_raw.as_ref()),
                    &hash,
                );
            }
        }
        // 整个 profile 的删除不传播：清单消失多半是 profile 被重建了一半，
        // 删掉另一边装好的插件代价太大。基线清掉，下一轮按「首次」重新对齐。
        Action::DeleteInUser | Action::DeleteInManaged => baseline.set(key.clone(), None),
    }
}

/// 把一个清单落到某一侧：依赖 → install → bundle 列表，失败则恢复原清单。
///
/// `install` 在该 home 的该 profile 里跑 `pnpm install`（经 `dsh plugin`）。
/// 分两步写是为了让运行中的 dsh（有 HMR）在 bundle 列表变化、触发重组时，
/// 包已经装好了——反过来就是「重组时导入失败、之后不再重试」。
pub(crate) fn apply_manifest(
    update: &ManifestUpdate,
    install: &dyn Fn(&Path, &str) -> Result<(), String>,
) -> Result<(), String> {
    let dir = update.home.join("profiles").join(&update.profile);
    let path = dir.join("package.json");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let previous = std::fs::read(&path).ok();
    let current: Value = previous
        .as_deref()
        .and_then(|raw| serde_json::from_slice(raw).ok())
        .unwrap_or(Value::Null);

    // 第一步：新依赖 + 旧 bundle 列表（只保留新依赖里仍在的第三方 bundle）。
    let mut staged = update.manifest.clone();
    let deps: BTreeSet<String> = staged
        .get("dependencies")
        .and_then(Value::as_object)
        .map(|d| d.keys().cloned().collect())
        .unwrap_or_default();
    let new_bundles = bundles_of(&update.manifest);
    let old_bundles: Vec<String> = if current.is_null() {
        new_bundles
            .iter()
            .filter(|b| b.starts_with("@deepseek-ai/"))
            .cloned()
            .collect()
    } else {
        bundles_of(&current)
    };
    let staged_bundles: Vec<String> = old_bundles
        .into_iter()
        .filter(|b| b.starts_with("@deepseek-ai/") || deps.contains(b))
        .collect();
    set_bundles(&mut staged, &staged_bundles);
    write_manifest(&path, &staged)?;

    if let Err(error) = install(&update.home, &update.profile) {
        // 恢复：否则下一轮会把「装了一半」的清单当成这一侧的新改动传回去。
        let restore = match &previous {
            Some(bytes) => {
                let _lock = FileLock::acquire(&path)?;
                write_atomic(&path, bytes)
            }
            None => std::fs::remove_file(&path).map_err(|e| e.to_string()),
        };
        if let Err(restore_error) = restore {
            warn!(path = %path.display(), %restore_error, "failed to restore dsh profile manifest");
        }
        return Err(error);
    }
    // 第二步：最终清单（含 bundle 列表）。
    write_manifest(&path, &update.manifest)
}

fn write_manifest(path: &Path, manifest: &Value) -> Result<(), String> {
    let _lock = FileLock::acquire(path)?;
    let mut text = serde_json::to_string_pretty(manifest).map_err(|e| e.to_string())?;
    text.push('\n');
    write_atomic(path, text.as_bytes())
}

// ========== 会话 ==========

/// dsh 的会话写租约是否正被持有。
///
/// - POSIX：对 `session.lock` 非阻塞 `flock`。探测本身会瞬时持锁，因此只在真要
///   复制之前调用。
/// - Windows：dsh 不落文件，而是建一个按锁路径命名的内核信号量
///   （`@deepseek-ai/dsh-session-persistence-jsonl` 的 `acquireLockHandleWin32`），
///   只在持有期间开着句柄、最后一个句柄关闭（含进程死亡）即销毁。所以「能按名字
///   打开」就等于「有人持有」，打不开（不存在）就是空闲——精确判定，不用猜。
pub(crate) fn session_is_live(dir: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::io::AsRawFd;
        let Ok(file) = std::fs::File::open(dir.join("session.lock")) else {
            return false;
        };
        let fd = file.as_raw_fd();
        // SAFETY: fd 在 file 存活期间有效；LOCK_NB 不会阻塞。
        let rc = unsafe { libc::flock(fd, libc::LOCK_EX | libc::LOCK_NB) };
        if rc == 0 {
            unsafe { libc::flock(fd, libc::LOCK_UN) };
            false
        } else {
            std::io::Error::last_os_error().raw_os_error() == Some(libc::EWOULDBLOCK)
        }
    }
    #[cfg(windows)]
    {
        use windows::core::HSTRING;
        use windows::Win32::Foundation::{CloseHandle, ERROR_FILE_NOT_FOUND};
        use windows::Win32::System::Threading::{OpenSemaphoreW, SYNCHRONIZATION_SYNCHRONIZE};
        let name = HSTRING::from(win32_session_lock_name(&dir.join("session.lock")));
        // SAFETY: 只按名字打开、立刻关闭，不等待也不改计数。
        unsafe {
            match OpenSemaphoreW(SYNCHRONIZATION_SYNCHRONIZE, false, &name) {
                Ok(handle) => {
                    let _ = CloseHandle(handle);
                    true
                }
                // 不存在 = 无人持有；其余错误（如拒绝访问）保守地当作活着。
                Err(error) => error.code() != ERROR_FILE_NOT_FOUND.to_hresult(),
            }
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = dir;
        false
    }
}

/// dsh 在 Windows 上给会话写租约起的内核对象名：
/// `Local\dsh-session-lock-<sha256(resolve(lockPath).toLowerCase())>`。
///
/// 这里复刻 Node `path.win32.resolve` 对绝对路径的规范化：`/` 换成 `\`、
/// 去掉 `\\?\` 前缀、合并重复分隔符（保留 UNC 开头）、去掉 `.`/`..` 段与末尾分隔符。
/// 任何一处不一致都会让我们算出别的名字、把活会话误判为空闲，所以有固定向量测试。
#[cfg_attr(not(windows), allow(dead_code))]
fn win32_session_lock_name(lock_path: &Path) -> String {
    let resolved = node_win32_resolve(&lock_path.to_string_lossy());
    format!(
        "Local\\dsh-session-lock-{}",
        sha256_hex(resolved.to_lowercase().as_bytes())
    )
}

#[cfg_attr(not(windows), allow(dead_code))]
fn node_win32_resolve(path: &str) -> String {
    let path = path.replace('/', "\\");
    let path = path
        .strip_prefix("\\\\?\\UNC\\")
        .map(|rest| format!("\\\\{rest}"))
        .or_else(|| path.strip_prefix("\\\\?\\").map(str::to_string))
        .unwrap_or(path);
    let (prefix, rest) = if let Some(rest) = path.strip_prefix("\\\\") {
        // UNC：\\server\share 作为根。
        let mut parts = rest.splitn(3, '\\');
        let server = parts.next().unwrap_or_default();
        let share = parts.next().unwrap_or_default();
        (
            format!("\\\\{server}\\{share}\\"),
            parts.next().unwrap_or_default().to_string(),
        )
    } else if path.len() >= 2 && path.as_bytes()[1] == b':' {
        (format!("{}\\", &path[..2]), path[2..].to_string())
    } else {
        (String::new(), path)
    };
    let mut segments: Vec<&str> = Vec::new();
    for segment in rest.split('\\') {
        match segment {
            "" | "." => {}
            ".." => {
                segments.pop();
            }
            other => segments.push(other),
        }
    }
    format!("{prefix}{}", segments.join("\\"))
}

/// 会话目录（不含锁文件）里最新的 mtime 与总字节数。
fn session_stamp(dir: &Path) -> Option<(SystemTime, u64)> {
    let mut files = BTreeSet::new();
    collect_files(dir, dir, false, &mut files);
    let mut newest: Option<SystemTime> = None;
    let mut size = 0;
    for rel in files {
        let Ok(meta) = std::fs::metadata(dir.join(&rel)) else {
            continue;
        };
        size += meta.len();
        if let Ok(modified) = meta.modified() {
            newest = Some(newest.map_or(modified, |n| n.max(modified)));
        }
    }
    newest.map(|t| (t, size))
}

/// `sessions/<cwd 段>/<会话 id>` 的相对路径（两边并集）。
fn session_dirs(managed: &Path, user: &Path) -> BTreeSet<PathBuf> {
    let mut out = BTreeSet::new();
    for root in [managed, user] {
        let Ok(groups) = std::fs::read_dir(root) else {
            continue;
        };
        for group in groups.flatten().filter(|e| e.path().is_dir()) {
            let Ok(sessions) = std::fs::read_dir(group.path()) else {
                continue;
            };
            for session in sessions.flatten().filter(|e| e.path().is_dir()) {
                out.insert(PathBuf::from(group.file_name()).join(session.file_name()));
            }
        }
    }
    out
}

fn sync_sessions(managed: &Path, user: &Path, report: &mut SyncReport) {
    let (m_root, u_root) = (managed.join("sessions"), user.join("sessions"));
    for rel in session_dirs(&m_root, &u_root) {
        let (m_dir, u_dir) = (m_root.join(&rel), u_root.join(&rel));
        let (src, dst, side) = match (session_stamp(&m_dir), session_stamp(&u_dir)) {
            (Some(_), None) => (m_dir, u_dir, Side::User),
            (None, Some(_)) => (u_dir, m_dir, Side::Managed),
            (Some((mt, ms)), Some((ut, us))) => {
                let same_time =
                    mt.max(ut).duration_since(mt.min(ut)).unwrap_or_default() <= MTIME_SLACK;
                if same_time && ms == us {
                    continue;
                }
                if newer(Some(mt), Some(ut)) || (same_time && ms > us) {
                    (m_dir, u_dir, Side::User)
                } else {
                    (u_dir, m_dir, Side::Managed)
                }
            }
            (None, None) => continue,
        };
        if session_is_live(&src) || session_is_live(&dst) {
            report.skipped_live.push(rel.display().to_string());
            continue;
        }
        match copy_session(&src, &dst) {
            Ok(()) => report
                .changes
                .push(format!("session {} -> {}", rel.display(), side.label())),
            Err(error) => report.errors.push(error),
        }
    }
}

fn copy_session(src: &Path, dst: &Path) -> Result<(), String> {
    let mut files = BTreeSet::new();
    collect_files(src, src, false, &mut files);
    for rel in files {
        let (from, to) = (src.join(&rel), dst.join(&rel));
        let unchanged = match (std::fs::metadata(&from), std::fs::metadata(&to)) {
            (Ok(a), Ok(b)) => a.len() == b.len() && a.modified().ok() == b.modified().ok(),
            _ => false,
        };
        if !unchanged {
            copy_preserving_mtime(&from, &to)?;
        }
    }
    Ok(())
}

// ========== 旧版每工作空间 home 的并入 ==========

/// 把旧版 `<data>/dsh/<workspaceKey>/` 与 `<data>/dsh-acp/<workspaceKey>/` 里的
/// 会话、附件与凭据并进托管 home。**旧目录原样保留**（可读、可回退），只复制。
///
/// 凭据只补托管 home 里没有的键：托管 home 已有的值是更新的决定。
pub(crate) fn migrate_legacy(data_dir: &Path, managed: &Path) -> SyncReport {
    let mut report = SyncReport::default();
    let mut homes: Vec<PathBuf> = Vec::new();
    for root in ["dsh", "dsh-acp"] {
        if let Ok(entries) = std::fs::read_dir(data_dir.join(root)) {
            homes.extend(entries.flatten().map(|e| e.path()).filter(|p| p.is_dir()));
        }
    }
    // 新的在前：同一个键多个旧 home 都有时，取最近写过的那份。
    homes.sort_by_key(|h| std::cmp::Reverse(mtime_of(&h.join(".credentials.yaml"))));
    let m_cred = managed.join(".credentials.yaml");
    for home in &homes {
        sync_sessions_one_way(
            &home.join("sessions"),
            &managed.join("sessions"),
            &mut report,
        );
        fill_missing(
            &home.join("attachments"),
            &managed.join("attachments"),
            &mut report,
        );
        let Some(old) = read_yaml_mapping(&home.join(".credentials.yaml")) else {
            continue;
        };
        let Ok(_lock) = FileLock::acquire(&m_cred) else {
            continue;
        };
        let mut doc = read_yaml_mapping(&m_cred).unwrap_or_default();
        let mut changed = false;
        for name in ["refs", "records"] {
            let mut sec = section(&doc, name);
            for (key, value) in section(&old, name) {
                if name == "records" && credential_record_is_local(&key) {
                    continue;
                }
                if let std::collections::btree_map::Entry::Vacant(slot) = sec.entry(key) {
                    report.changes.push(format!(
                        "legacy credentials {name}.{} from {}",
                        slot.key(),
                        home.display()
                    ));
                    slot.insert(value);
                    changed = true;
                }
            }
            put_section(&mut doc, name, sec);
        }
        if changed {
            doc.entry("version".into()).or_insert(1.into());
            if let Ok(text) = serde_yaml::to_string(&serde_yaml::Value::Mapping(doc)) {
                if let Err(error) = write_atomic(&m_cred, text.as_bytes()) {
                    report.errors.push(error);
                }
            }
        }
    }
    report
}

/// 单向：源里有、目标没有或更旧的会话复制过去（不碰活会话）。
fn sync_sessions_one_way(src_root: &Path, dst_root: &Path, report: &mut SyncReport) {
    for rel in session_dirs(src_root, &PathBuf::new()) {
        let (src, dst) = (src_root.join(&rel), dst_root.join(&rel));
        let src_stamp = session_stamp(&src);
        let dst_stamp = session_stamp(&dst);
        let newer_src = match (src_stamp, dst_stamp) {
            (Some(_), None) => true,
            (Some((st, _)), Some((dt, _))) => newer(Some(st), Some(dt)),
            _ => false,
        };
        if !newer_src {
            continue;
        }
        if session_is_live(&src) || session_is_live(&dst) {
            report.skipped_live.push(rel.display().to_string());
            continue;
        }
        match copy_session(&src, &dst) {
            Ok(()) => report
                .changes
                .push(format!("legacy session {}", rel.display())),
            Err(error) => report.errors.push(error),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn homes() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let root = tempfile::tempdir().unwrap();
        let managed = root.path().join("managed");
        let user = root.path().join("user");
        std::fs::create_dir_all(&managed).unwrap();
        std::fs::create_dir_all(&user).unwrap();
        (root, managed, user)
    }

    #[test]
    fn three_way_decisions() {
        use Action::*;
        let d = |b, m, u| decide(b, m, u, false, FirstContact::UserWins).0;
        assert_eq!(d(None, Some("a"), Some("a")), Nothing);
        assert_eq!(d(Some("a"), Some("b"), Some("a")), ToUser);
        assert_eq!(d(Some("a"), Some("a"), Some("b")), ToManaged);
        assert_eq!(d(Some("a"), Some("a"), None), DeleteInManaged);
        assert_eq!(d(Some("a"), None, Some("a")), DeleteInUser);
        assert_eq!(d(None, Some("a"), None), ToUser);
        // 首次关联：用户侧胜；清单则合并。
        assert_eq!(d(None, Some("a"), Some("b")), ToManaged);
        assert_eq!(
            decide(None, Some("a"), Some("b"), true, FirstContact::Merge).0,
            Merge
        );
        // 两边都改：mtime 新者胜，并记冲突。
        assert_eq!(
            decide(
                Some("x"),
                Some("a"),
                Some("b"),
                true,
                FirstContact::UserWins
            ),
            (ToUser, true)
        );
        assert_eq!(
            decide(
                Some("x"),
                Some("a"),
                Some("b"),
                false,
                FirstContact::UserWins
            ),
            (ToManaged, true)
        );
    }

    #[test]
    fn credentials_merge_per_key_and_keep_browser_secrets_local() {
        let (_root, managed, user) = homes();
        write(
            &user.join(".credentials.yaml"),
            "version: 1\nrefs:\n  DEEPSEEK_API_KEY: sk-user\nrecords:\n  client-connection/browser-session:\n    kind: grant\n    payload: user-secret\n",
        );
        write(
            &managed.join(".credentials.yaml"),
            "version: 1\nrefs:\n  OTHER_KEY: sk-managed\nrecords:\n  client-connection/browser-session:\n    kind: grant\n    payload: managed-secret\n",
        );
        let mut baseline = Baseline::default();
        let report = sync_homes(&managed, &user, &mut baseline);
        assert!(report.errors.is_empty(), "{:?}", report.errors);
        let m = std::fs::read_to_string(managed.join(".credentials.yaml")).unwrap();
        let u = std::fs::read_to_string(user.join(".credentials.yaml")).unwrap();
        for doc in [&m, &u] {
            assert!(
                doc.contains("sk-user") && doc.contains("sk-managed"),
                "{doc}"
            );
        }
        assert!(m.contains("managed-secret") && !m.contains("user-secret"));
        assert!(u.contains("user-secret") && !u.contains("managed-secret"));
        // 日志只有键名，没有值。
        assert!(report.changes.iter().all(|c| !c.contains("sk-")));

        // 用户删掉一个键 → 删除传播到托管侧。
        write(
            &user.join(".credentials.yaml"),
            "version: 1\nrefs:\n  OTHER_KEY: sk-managed\n",
        );
        sync_homes(&managed, &user, &mut baseline);
        let m = std::fs::read_to_string(managed.join(".credentials.yaml")).unwrap();
        assert!(!m.contains("sk-user"), "{m}");
    }

    #[test]
    fn first_link_lets_the_user_file_win_then_changes_flow_both_ways() {
        let (_root, managed, user) = homes();
        let rel = "profiles/web/cordis.patch.yml";
        write(&user.join(rel), "- id: llm-deepseek\n  config: {}\n");
        // 托管侧是 dsh 刚建好的模板，而且更新——首次关联不能让它盖掉用户的设置。
        write(&managed.join(rel), "[]\n");
        let mut baseline = Baseline::default();
        sync_homes(&managed, &user, &mut baseline);
        assert_eq!(
            std::fs::read_to_string(managed.join(rel)).unwrap(),
            "- id: llm-deepseek\n  config: {}\n"
        );
        // 之后在 CC-Panes 里改 → 回到用户侧。
        write(&managed.join(rel), "- id: changed\n");
        sync_homes(&managed, &user, &mut baseline);
        assert_eq!(
            std::fs::read_to_string(user.join(rel)).unwrap(),
            "- id: changed\n"
        );
    }

    #[test]
    fn skills_sync_but_the_system_dir_does_not() {
        let (_root, managed, user) = homes();
        write(&user.join("skills/mine/SKILL.md"), "---\nname: mine\n---\n");
        write(&user.join("skills/.system/x/SKILL.md"), "system");
        sync_homes(&managed, &user, &mut Baseline::default());
        assert!(managed.join("skills/mine/SKILL.md").is_file());
        assert!(!managed.join("skills/.system").exists());
    }

    #[test]
    fn manifests_ignore_the_hook_bridge_and_merge_on_first_contact() {
        let (_root, managed, user) = homes();
        write(
            &user.join("profiles/web/package.json"),
            &json!({"dependencies": {"user-plugin": "link:/abs/user-plugin"},
                "dsh": {"profile": {"bundles": ["@deepseek-ai/dsh-base", "@deepseek-ai/dsh-web-app", "user-plugin"]}}})
            .to_string(),
        );
        write(
            &managed.join("profiles/web/package.json"),
            &json!({"dependencies": {"@deepseek-ai/dsh-hooks-claude-code": "0.2.2-rc.5", "cc-plugin": "^1.0.0"},
                "dsh": {"profile": {"bundles": ["@deepseek-ai/dsh-base", "@deepseek-ai/dsh-web-app", "cc-plugin"]}}})
            .to_string(),
        );
        let report = sync_homes(&managed, &user, &mut Baseline::default());
        assert_eq!(report.manifests.len(), 2);
        let to_user = report.manifests.iter().find(|u| u.home == user).unwrap();
        let to_managed = report.manifests.iter().find(|u| u.home == managed).unwrap();
        // 用户侧拿到并集，但不会被塞进 CC-Panes 的 hooks 桥。
        let deps = to_user.manifest["dependencies"].as_object().unwrap();
        assert!(deps.contains_key("cc-plugin") && deps.contains_key("user-plugin"));
        assert!(!deps.contains_key("@deepseek-ai/dsh-hooks-claude-code"));
        // 托管侧保留自己的 hooks 桥。
        assert!(to_managed.manifest["dependencies"]
            .get("@deepseek-ai/dsh-hooks-claude-code")
            .is_some());
        assert_eq!(
            bundles_of(&to_user.manifest),
            [
                "@deepseek-ai/dsh-base",
                "@deepseek-ai/dsh-web-app",
                "user-plugin",
                "cc-plugin"
            ]
        );
    }

    #[test]
    fn a_bridge_only_difference_is_not_a_change() {
        let (_root, managed, user) = homes();
        let base =
            json!({"dependencies": {}, "dsh": {"profile": {"bundles": ["@deepseek-ai/dsh-base"]}}});
        let mut with_bridge = base.clone();
        with_bridge["dependencies"]["@deepseek-ai/dsh-hook-protocol"] = json!("0.2.2-rc.5");
        write(&user.join("profiles/web/package.json"), &base.to_string());
        write(
            &managed.join("profiles/web/package.json"),
            &with_bridge.to_string(),
        );
        let report = sync_homes(&managed, &user, &mut Baseline::default());
        assert!(report.manifests.is_empty());
    }

    #[test]
    fn relative_link_specs_become_absolute() {
        let dir = tempfile::tempdir().unwrap();
        let profile = dir.path().join("profiles/web");
        let plugin = dir.path().join("plugin");
        std::fs::create_dir_all(&profile).unwrap();
        std::fs::create_dir_all(&plugin).unwrap();
        let spec = absolutize_spec("link:../../plugin", &profile);
        assert_eq!(
            spec,
            format!("link:{}", std::fs::canonicalize(&plugin).unwrap().display())
        );
        assert_eq!(absolutize_spec("^1.2.0", &profile), "^1.2.0");
    }

    #[test]
    fn manifest_apply_installs_before_publishing_the_bundle_list() {
        let (_root, managed, _user) = homes();
        let path = managed.join("profiles/web/package.json");
        write(
            &path,
            &json!({"dependencies": {}, "dsh": {"profile": {"bundles": ["@deepseek-ai/dsh-base"]}}}).to_string(),
        );
        let target = json!({"dependencies": {"p": "link:/x"},
            "dsh": {"profile": {"bundles": ["@deepseek-ai/dsh-base", "p"]}}});
        let update = ManifestUpdate {
            home: managed.clone(),
            profile: "web".into(),
            manifest: target.clone(),
            baseline_key: "k".into(),
            baseline_hash: "h".into(),
        };
        let seen = std::cell::RefCell::new(None);
        apply_manifest(&update, &|_, _| {
            let staged: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
            *seen.borrow_mut() = Some(staged);
            Ok(())
        })
        .unwrap();
        let staged = seen.into_inner().unwrap();
        assert_eq!(staged["dependencies"]["p"], "link:/x");
        assert_eq!(
            bundles_of(&staged),
            ["@deepseek-ai/dsh-base"],
            "install 时 bundle 列表还没变"
        );
        let after: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(after, target);

        // install 失败 → 恢复原清单。
        let before = std::fs::read(&path).unwrap();
        let mut failing = update.clone();
        failing.manifest["dependencies"]["q"] = json!("^1");
        assert!(apply_manifest(&failing, &|_, _| Err("pnpm missing".into())).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), before);
        assert!(!managed.join("profiles/web/package.json.lock").exists());
    }

    #[test]
    fn sessions_copy_whole_directories_newest_wins() {
        let (_root, managed, user) = homes();
        let rel = "sessions/--proj--/abc";
        write(&user.join(rel).join("session.v4.jsonl.zstd"), "user-log");
        write(&user.join(rel).join("session.lock"), "");
        let report = sync_homes(&managed, &user, &mut Baseline::default());
        assert!(report.errors.is_empty(), "{:?}", report.errors);
        assert_eq!(
            std::fs::read_to_string(managed.join(rel).join("session.v4.jsonl.zstd")).unwrap(),
            "user-log"
        );
        assert!(
            !managed.join(rel).join("session.lock").exists(),
            "租约文件不复制"
        );
        // 已同步（mtime 保留）→ 第二轮无事可做。
        let again = sync_homes(&managed, &user, &mut Baseline::default());
        assert!(again.changes.iter().all(|c| !c.starts_with("session")));
    }

    #[cfg(unix)]
    #[test]
    fn a_session_whose_lease_is_held_is_left_alone() {
        use std::os::unix::io::AsRawFd;
        let (_root, managed, user) = homes();
        let dir = user.join("sessions/--proj--/live");
        write(&dir.join("session.v4.jsonl.zstd"), "in-flight");
        write(&dir.join("session.lock"), "");
        let holder = std::fs::File::open(dir.join("session.lock")).unwrap();
        assert_eq!(
            unsafe { libc::flock(holder.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) },
            0
        );
        let report = sync_homes(&managed, &user, &mut Baseline::default());
        assert_eq!(report.skipped_live, ["--proj--/live"]);
        assert!(!managed.join("sessions/--proj--/live").exists());
        drop(holder);
        let report = sync_homes(&managed, &user, &mut Baseline::default());
        assert!(report.skipped_live.is_empty());
        assert!(managed
            .join("sessions/--proj--/live/session.v4.jsonl.zstd")
            .is_file());
    }

    #[test]
    fn storages_and_installed_trees_are_never_synced() {
        let (_root, managed, user) = homes();
        write(&user.join("storages/workspace.json"), "{}");
        write(
            &user.join("profiles/web/pnpm-lock.yaml"),
            "lockfileVersion: '9.0'",
        );
        write(&user.join("profiles/web/node_modules/x/index.js"), "");
        write(&user.join("profiles/desktop/cordis.patch.yml"), "[]");
        write(&user.join(".anonymous-user-id"), "id");
        sync_homes(&managed, &user, &mut Baseline::default());
        for rel in [
            "storages",
            "profiles/web/pnpm-lock.yaml",
            "profiles/web/node_modules",
            "profiles/desktop",
            ".anonymous-user-id",
        ] {
            assert!(!managed.join(rel).exists(), "{rel} must not be synced");
        }
    }

    #[test]
    fn legacy_homes_contribute_sessions_and_missing_keys_only() {
        let root = tempfile::tempdir().unwrap();
        let data = root.path();
        let managed = data.join("dsh-home");
        write(
            &managed.join(".credentials.yaml"),
            "version: 1\nrefs:\n  DEEPSEEK_API_KEY: sk-new\n",
        );
        let old = data.join("dsh/ws-1234");
        write(
            &old.join(".credentials.yaml"),
            "version: 1\nrefs:\n  DEEPSEEK_API_KEY: sk-old\n  X_KEY: sk-x\n",
        );
        write(&old.join("sessions/--p--/s1/session.v4.jsonl.zstd"), "log");
        let report = migrate_legacy(data, &managed);
        assert!(report.errors.is_empty(), "{:?}", report.errors);
        let cred = std::fs::read_to_string(managed.join(".credentials.yaml")).unwrap();
        assert!(cred.contains("sk-new") && !cred.contains("sk-old") && cred.contains("sk-x"));
        assert!(managed
            .join("sessions/--p--/s1/session.v4.jsonl.zstd")
            .is_file());
        assert!(
            old.join("sessions/--p--/s1/session.v4.jsonl.zstd")
                .is_file(),
            "旧目录保留"
        );
    }

    #[test]
    fn file_lock_takes_over_a_dead_holder() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("f");
        // 一个肯定不存在的 pid。
        std::fs::write(dir.path().join("f.lock"), "2147483000\n").unwrap();
        let lock = FileLock::acquire(&target).unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.path().join("f.lock")).unwrap(),
            format!("{}\n", std::process::id())
        );
        drop(lock);
        assert!(!dir.path().join("f.lock").exists());
    }

    /// 固定向量来自 Node：
    /// `crypto.createHash("sha256").update(path.win32.resolve(p).toLowerCase())`。
    /// 名字算错 = 活会话被当成空闲去覆盖，必须与 dsh 逐字节一致。
    #[test]
    fn win32_lock_name_matches_node() {
        assert_eq!(
            win32_session_lock_name(Path::new(
                "C:/Users/Me/.dsh/sessions/--p--/abc/session.lock"
            )),
            "Local\\dsh-session-lock-61aaf7d0d3a6771fd71bab66b377444880b0103084e8741d9ce20ae20af42f58"
        );
        assert_eq!(
            win32_session_lock_name(Path::new(
                r"C:\Users\Me\AppData\Roaming\com.ccpanes\dsh-home\sessions\g\s1\session.lock"
            )),
            "Local\\dsh-session-lock-a7da24694ca57ecf83585fb1feb4515a8f7d588a0842e6cf3bc0594bab84ef30"
        );
    }

    #[test]
    fn node_win32_resolve_normalizes_like_node() {
        assert_eq!(node_win32_resolve(r"\\?\C:\a\\b\.\c\..\d\"), r"C:\a\b\d");
        assert_eq!(node_win32_resolve("C:/a/b"), r"C:\a\b");
        assert_eq!(
            node_win32_resolve(r"\\?\UNC\srv\share\x\y"),
            r"\\srv\share\x\y"
        );
    }

    /// Windows：dsh 持有租约时信号量存在 → 活；释放后 → 空闲。
    #[cfg(windows)]
    #[test]
    fn a_session_whose_semaphore_is_held_is_live() {
        use windows::core::HSTRING;
        use windows::Win32::Foundation::CloseHandle;
        use windows::Win32::System::Threading::CreateSemaphoreW;
        let dir = tempfile::tempdir().unwrap();
        assert!(!session_is_live(dir.path()));
        let name = HSTRING::from(win32_session_lock_name(&dir.path().join("session.lock")));
        let handle = unsafe { CreateSemaphoreW(None, 1, 1, &name) }.unwrap();
        assert!(session_is_live(dir.path()));
        unsafe { CloseHandle(handle) }.unwrap();
        assert!(!session_is_live(dir.path()));
    }
}
