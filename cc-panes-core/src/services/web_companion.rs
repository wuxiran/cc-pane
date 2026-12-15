//! Process ownership shared by the desktop fallback and background daemon.
use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use crate::models::settings::WebAccessSettings;
use crate::utils::{no_window_command, AppPaths, AppResult};
use serde::{Deserialize, Serialize};
use tracing::{debug, info, warn};

use super::process_guard::{configure_command, ProcessGuard};
use crate::utils::AppError;

const WEB_BIN_ENV: &str = "CCPANES_WEB_BIN";
/// 与 cc-panes-web `web_auth::CONTROL_TOKEN_ENV` 同名：每次拉起 web 进程都换一个，
/// 桌面端凭它（只限本机直连、只限网页会话管理接口）列出 / 吊销网页登录会话。
const WEB_CONTROL_TOKEN_ENV: &str = "CCPANES_WEB_CONTROL_TOKEN";
/// 随附 web 服务继承的桌面租约身份（cc-panes-web `--app-instance-id` 的 env 形式）。
const APP_INSTANCE_ID_ENV: &str = "CCPANES_APP_INSTANCE_ID";
/// Companion mode always opens the shared database as a follower.
const WEB_COMPANION_ENV: &str = "CCPANES_WEB_COMPANION";
/// cc-panes-web `--daemon-manifest` in environment form.
const DAEMON_MANIFEST_ENV: &str = "CCPANES_TERMINAL_DAEMON_MANIFEST";

/// `stop()` 等待 web 进程优雅退出的上限，超时即强杀。
/// 有界是硬要求：`stop()` 会在 UI 线程和退出路径上跑，不能无限阻塞。
const STOP_GRACE: Duration = Duration::from_secs(3);

/// 拉起后观察这么久：参数/配置被 web 进程拒绝时它会在这段时间内退出
/// （如非回环 host 校验失败），此时必须报错而不是报告 running=true。
/// 有界且短：`start()` 也会在应用 setup 路径上同步调用。
const STARTUP_PROBE: Duration = Duration::from_millis(800);
/// 进程退出后等 stderr 读线程收尾的上限。
const STDERR_DRAIN_WAIT: Duration = Duration::from_millis(300);
/// 保留的 stderr 尾部行数（用于启动失败时的错误信息）。
const STDERR_TAIL_LINES: usize = 20;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WebAccessStatus {
    pub enabled: bool,
    pub running: bool,
    pub pid: Option<u32>,
    pub url: String,
    pub bind_host: String,
    pub port: u16,
    pub lan_requested: bool,
    pub lan_active: bool,
    pub auth_required: bool,
    pub password_configured: bool,
    /// Present only when the daemon owns Mesh discovery. False means it
    /// deliberately withdrew the announcement or has not registered it yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mesh_advertising: Option<bool>,
}

/// v2: the daemon owns Web only with the explicit `background.web` grant.
pub const CAPABILITY: &str = "web_companion_v2";
/// Pre-grant daemons started Web from the default `webAccess.enabled`. The
/// desktop never delegates to them; it only asks them to stop their child.
pub const LEGACY_CAPABILITY: &str = "web_companion_v1";
pub const PATH: &str = "/api/daemon/web-companion";

// Struct variants make deny_unknown_fields effective even when the body
// should have no parameters. Serde's unit variants otherwise skip extra fields.
#[derive(Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "op", rename_all = "camelCase", deny_unknown_fields)]
pub enum Operation {
    Status {},
    Control {},
    Attach {},
    Start {},
    Restart {},
    Stop {},
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Reply {
    /// False only if the daemon has relinquished the companion and the
    /// desktop should use the normal local lifecycle.
    pub managed: bool,
    pub status: WebAccessStatus,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub control: Option<(u16, String)>,
}

/// The lock is independent of the port. Two processes choosing different ports
/// during a settings change must still use one web instance for this data dir.
struct Ownership(std::fs::File);
impl Ownership {
    fn try_acquire(paths: &AppPaths) -> AppResult<Self> {
        Self::try_acquire_in(&paths.runtime_dir())
    }

    fn try_acquire_in(dir: &Path) -> AppResult<Self> {
        std::fs::create_dir_all(dir)?;
        let file = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(dir.join("web-companion.lock"))?;
        file.try_lock()
            .map_err(|_| AppError::coded("WEB_BUSY", "Another host owns Web access"))?;
        Ok(Self(file))
    }
}

/// True only if no process (this one included) holds the Web ownership lock for
/// this runtime directory, i.e. nobody is running a Web server for it now.
pub fn ownership_free(runtime_dir: &Path) -> bool {
    Ownership::try_acquire_in(runtime_dir).is_ok()
}

impl Drop for Ownership {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

pub struct ManagedLaunch<'a> {
    pub manifest: &'a Path,
    pub config_path: &'a Path,
}

struct WebAccessProcess {
    _owner: Ownership,
    child: Child,
    /// OS 级兜底：宿主以任何方式消失（正常退出/panic/崩溃/taskkill /F）时，
    /// 内核负责收掉这个子进程**及其整棵后代树**。
    ///
    /// 下面 `stop()` 的协作式关闭只覆盖正常退出路径；异常路径靠这个 guard。
    ///
    /// 不要依赖字段声明顺序做时序保证：`Child` 的自动 drop **既不 kill 也不 wait**
    /// （只关句柄），所以 `child` 与 `guard` 谁先 drop 都不改变"是否等到子进程退出"。
    /// 真正的回收时序全在 `stop()` 里显式完成；这里的顺序无语义
    /// （评审指出过一版注释在这点上写错了）。
    guard: ProcessGuard,
    port: u16,
    bind_host: String,
    control_token: String,
    /// 拉起时 manifest 里的 daemon 地址（没有 manifest / 读不出为 `None`）。
    /// web 进程只在启动时读一次 manifest，之后 daemon 被替换它不会知道——
    /// 桌面据此判断要不要把它重启（见 `restart_if_daemon_changed`）。
    daemon_addr: Option<String>,
}

/// daemon 换了地址后，正在跑的随附 web 服务是否必须重启。
///
/// web 进程没在跑就不用管（下次启动自然读到新 manifest）；拉起时记下的地址与现在一致
/// 也不用动。拉起时没有 manifest（`None`，它在用独立会话池）而现在有 daemon 了，同样
/// 要重启，否则手机 / 浏览器看到的会话与桌面不是同一批。
fn web_needs_restart_for_daemon(running: bool, started_with: Option<&str>, current: &str) -> bool {
    running && started_with != Some(current)
}

#[derive(Default)]
pub struct WebChild {
    process: Mutex<Option<WebAccessProcess>>,
}

impl WebChild {
    pub fn status(&self, settings: &WebAccessSettings) -> WebAccessStatus {
        let mut guard = self.process.lock().unwrap_or_else(|err| err.into_inner());
        let running = guard
            .as_mut()
            .is_some_and(|process| match process.child.try_wait() {
                Ok(None) => true,
                Ok(Some(_)) | Err(_) => false,
            });
        if !running {
            *guard = None;
        }
        let pid = guard.as_ref().map(|process| process.child.id());
        let bind_host = guard
            .as_ref()
            .map(|process| process.bind_host.clone())
            .unwrap_or_else(|| desired_bind_host(settings));
        let port = guard
            .as_ref()
            .map(|process| process.port)
            .unwrap_or(settings.port);

        WebAccessStatus {
            enabled: settings.enabled,
            running,
            pid,
            url: local_url(port),
            bind_host,
            port,
            lan_requested: settings.allow_lan,
            lan_active: settings.allow_lan && settings.auth_required(),
            auth_required: settings.auth_required(),
            password_configured: settings.password_configured(),
            mesh_advertising: None,
        }
    }

    /// [daemon_expected]：终端设置里是否开启了会话共享（daemon）。
    /// 开了但 manifest 不存在时告警——此时 Web 端会退回独立会话池，
    /// 手机/浏览器看到的会话与桌面不是同一批。
    pub fn start(
        &self,
        app_paths: &AppPaths,
        resource_dir: Option<&Path>,
        settings: &WebAccessSettings,
        daemon_expected: bool,
    ) -> AppResult<WebAccessStatus> {
        self.launch(app_paths, resource_dir, settings, daemon_expected, None)
    }

    pub fn launch(
        &self,
        app_paths: &AppPaths,
        resource_dir: Option<&Path>,
        settings: &WebAccessSettings,
        daemon_expected: bool,
        managed: Option<ManagedLaunch<'_>>,
    ) -> AppResult<WebAccessStatus> {
        if !settings.enabled {
            self.stop();
            return Ok(self.status(settings));
        }

        let bind_host = if managed.is_some()
            && std::env::var("CCPANES_WEB_LOOPBACK_ONLY").as_deref() == Ok("1")
        {
            "127.0.0.1".to_owned()
        } else {
            desired_bind_host(settings)
        };
        if let Some(status) = self.reuse_running(settings, &bind_host) {
            return Ok(status);
        }

        self.stop();
        let owner = Ownership::try_acquire(app_paths)?;
        let binary = resolve_web_binary(resource_dir)?;
        let mut command = no_window_command(&binary);
        command
            .arg("--port")
            .arg(settings.port.to_string())
            .arg("--host")
            .arg(&bind_host)
            .arg("--cwd")
            .arg(app_paths.data_dir())
            .arg("--data-dir")
            .arg(app_paths.data_dir())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());

        if let Some(dist_dir) = resolve_web_dist_dir(resource_dir) {
            command.env("CCPANES_WEB_DIST_DIR", dist_dir);
        }
        let control_token = generate_control_token();
        command.env(WEB_CONTROL_TOKEN_ENV, &control_token);

        let daemon_addr = match managed {
            Some(options) => {
                let client =
                    crate::services::TerminalDaemonClient::from_manifest_path(options.manifest)?;
                // A background process outlives any particular desktop. It claims
                // sessions under its own identity, never a departing UI's identity.
                command
                    .env(WEB_COMPANION_ENV, "1")
                    .env_remove(APP_INSTANCE_ID_ENV)
                    .arg("--daemon-manifest")
                    .arg(options.manifest)
                    .arg("--managed-config")
                    .arg(options.config_path)
                    .arg("--db-mode")
                    .arg("follower")
                    .stdin(Stdio::piped());
                Some(client.addr().to_owned())
            }
            None => {
                let manifest = app_paths.runtime_dir().join("daemon-manifest.json");
                configure_companion_command(&mut command, &manifest, daemon_expected)
            }
        };

        // Unix：把子进程放进自己的进程组，之后可整组收；Windows：spawn 后再挂 Job。
        // macOS：由本 app 直接 spawn（进程组不影响 TCC 归属），它拉起的会话的隐私授权
        // 记在 CC-Panes 名下；不要改成经 launchd / open / disclaim 启动。
        configure_command(&mut command);

        let mut child = command.spawn().map_err(|error| {
            AppError::from(format!(
                "failed to start Web access server {}: {}",
                binary.display(),
                error
            ))
        })?;

        // 必须在把它登记为 running **之前**挂上 guard。挂不上就说明这个子进程不受
        // 保护、可能活得比宿主久，那宁可杀掉它并让本次启动失败——留一个收不掉的
        // 孤儿进程占着端口，比启动失败难排查得多。
        let guard = match ProcessGuard::attach(&child) {
            Ok(guard) => guard,
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(AppError::from(format!(
                    "failed to guard Web access server process: {error}"
                )));
            }
        };

        info!(
            binary = %binary.display(),
            port = settings.port,
            bind_host,
            "Web access server start requested"
        );

        let stderr = spawn_stderr_drain(&mut child);
        if let Some(error) = probe_early_exit(&mut child, &stderr) {
            warn!(error = %error, "Web access server failed to start");
            // 已退出：只需回收；guard 随作用域释放。
            let _ = child.wait();
            return Err(AppError::from(error));
        }

        *self.process.lock().unwrap_or_else(|err| err.into_inner()) = Some(WebAccessProcess {
            _owner: owner,
            child,
            guard,
            port: settings.port,
            bind_host,
            control_token,
            daemon_addr,
        });
        Ok(self.status(settings))
    }

    /// daemon 被替换（升级 / 隐私归属漂移后重建 / 崩溃后重连）之后调用：随附 web 服务
    /// 若还连着旧地址就重启它，让它重新读 manifest。返回是否真的重启了。
    ///
    /// 不重启的后果是手机 / 浏览器的会话列表一直 500、终端全空（v0.13.6 实际撞到：
    /// 应用启动后 2 秒 daemon 因 TCC 归属漂移被换掉，web 进程一直连着已退出的那个）。
    pub fn restart_if_daemon_changed(
        &self,
        app_paths: &AppPaths,
        resource_dir: Option<&Path>,
        settings: &WebAccessSettings,
        daemon_expected: bool,
        current_daemon_addr: &str,
    ) -> AppResult<bool> {
        let needs_restart = {
            let mut guard = self.process.lock().unwrap_or_else(|err| err.into_inner());
            let running = guard
                .as_mut()
                .is_some_and(|process| matches!(process.child.try_wait(), Ok(None)));
            let started_with = guard
                .as_ref()
                .and_then(|process| process.daemon_addr.as_deref());
            web_needs_restart_for_daemon(running, started_with, current_daemon_addr)
        };
        if !needs_restart {
            return Ok(false);
        }
        info!(
            daemon_addr = current_daemon_addr,
            "terminal daemon changed; restarting Web access server so it follows the new daemon"
        );
        self.restart(app_paths, resource_dir, settings, daemon_expected)?;
        Ok(true)
    }

    /// 正在运行的（本进程拉起的）Web 服务的端口与控制令牌；没在跑时为 `None`。
    pub fn control_endpoint(&self) -> Option<(u16, String)> {
        let mut guard = self.process.lock().unwrap_or_else(|err| err.into_inner());
        let process = guard.as_mut()?;
        if !matches!(process.child.try_wait(), Ok(None)) {
            *guard = None;
            return None;
        }
        Some((process.port, process.control_token.clone()))
    }

    pub fn restart(
        &self,
        app_paths: &AppPaths,
        resource_dir: Option<&Path>,
        settings: &WebAccessSettings,
        daemon_expected: bool,
    ) -> AppResult<WebAccessStatus> {
        self.stop();
        self.start(app_paths, resource_dir, settings, daemon_expected)
    }

    /// 协作式关闭：先请求整棵进程树退出，给一小段宽限期，超时再强杀。
    ///
    /// 原来只有 `child.kill()`——CLAUDE.md 记着「`kill()` 只杀直接子进程」，
    /// web 进程再派生的孙子进程会留下来占着端口。现在收的是整棵树。
    ///
    /// 宽限期必须有界（`STOP_GRACE`）：`stop()` 会在 UI 线程与应用退出路径上被调用，
    /// 无限等待会让关窗卡死。
    pub fn stop(&self) {
        // 锁只用来把进程记录取出来，**等待必须在锁外**：宽限期最长 3s，
        // 攥着锁等会让并发的 status()/start()/restart() 全部堵在同一把锁上，
        // 应用退出路径也跟着同步延迟。（这是原分支就有的设计，抽取时一度丢失。）
        let process = {
            let mut guard = self.process.lock().unwrap_or_else(|err| err.into_inner());
            guard.take()
        };
        let Some(mut process) = process else {
            return;
        };

        process.guard.request_terminate(&mut process.child);

        let deadline = Instant::now() + STOP_GRACE;
        loop {
            match process.child.try_wait() {
                // 已退出：Child 已被回收，不能再 wait，直接返回。
                Ok(Some(_)) => return,
                Ok(None) => {}
                Err(error) => {
                    warn!(error = %error, "failed to poll Web access server exit");
                    break;
                }
            }
            if Instant::now() >= deadline {
                warn!(
                    grace_ms = STOP_GRACE.as_millis(),
                    "Web access server did not exit gracefully; force killing"
                );
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }

        process.guard.force_kill(&mut process.child);
        // force_kill 已对直接子进程发过 kill，这里的 wait 只是回收僵尸，
        // 正常情况下立即返回。若内核层面连 kill 都失败（权限异常等），
        // 宁可在这里阻塞也不要留一个 unreaped 子进程——但这属于不可恢复态，
        // 已在上面打了 warn 供排查。
        let _ = process.child.wait();
    }

    fn reuse_running(
        &self,
        settings: &WebAccessSettings,
        bind_host: &str,
    ) -> Option<WebAccessStatus> {
        let mut guard = self.process.lock().unwrap_or_else(|err| err.into_inner());
        let process = guard.as_mut()?;
        let still_running = matches!(process.child.try_wait(), Ok(None));
        if !still_running {
            *guard = None;
            return None;
        }
        if process.port == settings.port && process.bind_host == bind_host {
            drop(guard);
            return Some(self.status(settings));
        }
        None
    }
}

/// stderr 读线程：逐行转 debug 日志，保留尾部若干行；读到 EOF 时通知 `done`。
/// 必须持续读取——管道写满会让子进程阻塞。
struct StderrTail {
    lines: Arc<Mutex<VecDeque<String>>>,
    done: Option<mpsc::Receiver<()>>,
}

fn spawn_stderr_drain(child: &mut Child) -> StderrTail {
    let lines = Arc::new(Mutex::new(VecDeque::new()));
    let Some(stderr) = child.stderr.take() else {
        return StderrTail { lines, done: None };
    };
    let (tx, rx) = mpsc::channel();
    let sink = lines.clone();
    let spawned = std::thread::Builder::new()
        .name("web-access-stderr".into())
        .spawn(move || {
            collect_stderr_lines(stderr, &sink);
            let _ = tx.send(());
        });
    if let Err(error) = spawned {
        warn!(error = %error, "failed to spawn Web access stderr reader");
        return StderrTail { lines, done: None };
    }
    StderrTail {
        lines,
        done: Some(rx),
    }
}

fn collect_stderr_lines(stderr: impl Read, sink: &Mutex<VecDeque<String>>) {
    for line in BufReader::new(stderr).lines() {
        let Ok(line) = line else { break };
        debug!(target: "cc_panes_web", "{line}");
        let mut tail = sink.lock().unwrap_or_else(|err| err.into_inner());
        if tail.len() == STDERR_TAIL_LINES {
            tail.pop_front();
        }
        tail.push_back(line);
    }
}

/// 在 [`STARTUP_PROBE`] 内轮询子进程；提前退出时返回带退出码与 stderr 尾部的错误信息。
fn probe_early_exit(child: &mut Child, stderr: &StderrTail) -> Option<String> {
    let deadline = Instant::now() + STARTUP_PROBE;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(50));
            }
            Ok(None) => return None,
            Err(error) => {
                warn!(error = %error, "failed to poll Web access server during startup");
                return None;
            }
        }
    };
    if let Some(done) = stderr.done.as_ref() {
        let _ = done.recv_timeout(STDERR_DRAIN_WAIT);
    }
    let tail = stderr.lines.lock().unwrap_or_else(|err| err.into_inner());
    Some(early_exit_message(&status.to_string(), tail.iter()))
}

fn early_exit_message<'a>(status: &str, stderr: impl Iterator<Item = &'a String>) -> String {
    let reason: Vec<&str> = stderr
        .map(|line| line.trim())
        .filter(|line| !line.is_empty())
        .collect();
    let start = reason.len().saturating_sub(3);
    let reason = reason[start..].join(" | ");
    if reason.is_empty() {
        format!("Web access server exited during startup ({status})")
    } else {
        format!("Web access server exited during startup ({status}): {reason}")
    }
}

fn generate_control_token() -> String {
    use rand::RngCore;
    let mut bytes = [0_u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

pub fn local_url(port: u16) -> String {
    format!("http://127.0.0.1:{port}/")
}

fn desired_bind_host(settings: &WebAccessSettings) -> String {
    // 允许其他设备连接时也要监听所有网卡（docs/111）；鉴权由 cc-panes-web 按令牌把关。
    if (settings.allow_lan && settings.auth_required()) || settings.allow_devices {
        "0.0.0.0".to_string()
    } else {
        "127.0.0.1".to_string()
    }
}

pub fn resolve_web_binary(resource_dir: Option<&Path>) -> AppResult<PathBuf> {
    let binary_name = web_binary_name();

    if let Ok(explicit) = std::env::var(WEB_BIN_ENV) {
        let path = PathBuf::from(explicit);
        if path.exists() {
            return Ok(path);
        }
    }

    if let Some(resource_dir) = resource_dir {
        let candidate = resource_dir.join("binaries").join(binary_name);
        if candidate.exists() {
            return Ok(candidate);
        }
    }

    if let Ok(exe_path) = std::env::current_exe() {
        if let Some(exe_dir) = exe_path.parent() {
            let candidate = exe_dir.join("binaries").join(binary_name);
            if candidate.exists() {
                return Ok(candidate);
            }

            let candidate = exe_dir.join(binary_name);
            if candidate.exists() {
                return Ok(candidate);
            }

            #[cfg(target_os = "macos")]
            if let Some(contents_dir) = exe_dir.parent() {
                let candidate = contents_dir
                    .join("Resources")
                    .join("binaries")
                    .join(binary_name);
                if candidate.exists() {
                    return Ok(candidate);
                }
            }
        }
    }

    for candidate in workspace_web_candidates(binary_name) {
        if candidate.exists() {
            return Ok(candidate);
        }
    }

    Err(AppError::from(format!(
        "cc-panes-web binary not found; set {WEB_BIN_ENV} or run `cargo build -p cc-panes-web`"
    )))
}

fn resolve_web_dist_dir(resource_dir: Option<&Path>) -> Option<PathBuf> {
    if let Ok(explicit) = std::env::var("CCPANES_WEB_DIST_DIR") {
        let path = PathBuf::from(explicit);
        if path.join("index.html").exists() {
            return Some(path);
        }
    }

    if let Some(resource_dir) = resource_dir {
        let candidate = resource_dir.join("resources").join("web-dist");
        if candidate.join("index.html").exists() {
            return Some(candidate);
        }
    }

    workspace_web_dist_candidates()
        .into_iter()
        .find(|candidate| candidate.join("index.html").exists())
}

fn workspace_web_dist_candidates() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Ok(current_dir) = std::env::current_dir() {
        roots.push(current_dir);
    }
    if let Ok(exe_path) = std::env::current_exe() {
        if let Some(exe_dir) = exe_path.parent() {
            roots.push(exe_dir.to_path_buf());
        }
    }

    let mut candidates = Vec::new();
    for root in roots {
        let mut dir = root.as_path();
        for _ in 0..6 {
            candidates.push(dir.join("dist"));
            candidates.push(dir.join("resources").join("web-dist"));
            candidates.push(dir.join("src-tauri").join("resources").join("web-dist"));
            if let Some(parent) = dir.parent() {
                dir = parent;
            } else {
                break;
            }
        }
    }
    candidates
}

fn workspace_web_candidates(binary_name: &str) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Ok(current_dir) = std::env::current_dir() {
        roots.push(current_dir);
    }
    if let Ok(exe_path) = std::env::current_exe() {
        if let Some(exe_dir) = exe_path.parent() {
            roots.push(exe_dir.to_path_buf());
        }
    }

    let mut candidates = Vec::new();
    for root in roots {
        let mut dir = root.as_path();
        for _ in 0..6 {
            candidates.push(dir.join("target").join("debug").join(binary_name));
            candidates.push(dir.join("target").join("release").join(binary_name));
            if let Some(parent) = dir.parent() {
                dir = parent;
            } else {
                break;
            }
        }
    }
    candidates
}

fn web_binary_name() -> &'static str {
    if cfg!(windows) {
        "cc-panes-web.exe"
    } else {
        "cc-panes-web"
    }
}

/// 随附身份：companion 标记无条件设置；daemon manifest 在时再加上 daemon 地址与租约身份。
/// 返回拉起时连的 daemon 地址（用于之后判断 daemon 是否换代）。
fn configure_companion_command(
    command: &mut std::process::Command,
    daemon_manifest: &Path,
    daemon_expected: bool,
) -> Option<String> {
    command.env(WEB_COMPANION_ENV, "1");
    let mut daemon_addr = None;
    // The daemon never removes its manifest, and cc-panes-web exits when the
    // daemon fails its health probe. Only hand over a manifest that answers now
    // (legacy daemons included); otherwise fall back to an isolated pool.
    let reachable = crate::services::TerminalDaemonClient::from_manifest_path(daemon_manifest)
        .ok()
        .map(|client| client.with_timeout(std::time::Duration::from_secs(2)))
        // The same two requests cc-panes-web makes before it accepts a daemon.
        .filter(|client| client.health().is_ok() && client.status().is_ok());
    if let Some(client) = reachable {
        daemon_addr = Some(client.addr().to_string());
        command.arg("--daemon-manifest").arg(daemon_manifest);
        // 随附 web 服务与本桌面实例是同一安装：让它以本进程的租约身份访问 daemon，
        // 否则手机/浏览器写入会被判成「另一个 CC-Panes 实例」，单实例下自己抢自己。
        // 走环境变量而非 CLI 参数：旧版 cc-panes-web 不认识的变量会被忽略，不会启动失败。
        // 子进程由 ProcessGuard 绑定在本进程生命周期内，不会带着旧身份活过宿主。
        command.env(APP_INSTANCE_ID_ENV, crate::services::app_instance_id());
    } else {
        // clap also reads the manifest from the environment: an inherited value
        // must not bring back the manifest this launch just rejected.
        command.env_remove(DAEMON_MANIFEST_ENV);
    }
    if daemon_addr.is_none() && (daemon_expected || daemon_manifest.exists()) {
        warn!(
            manifest = %daemon_manifest.display(),
            "terminal daemon expected but its manifest is missing or unreachable; \
             Web server will use an isolated session pool (sessions won't match desktop)"
        );
    }
    daemon_addr
}

#[cfg(test)]
mod tests;

/// Read a single consistent settings snapshot. `webAccess.enabled` defaults to
/// true and every settings save persists it, so it is never a headless request.
/// The daemon owns the Web companion only with the dedicated `background.web`
/// grant, which only an explicit change in the local settings form can write.
pub struct Policy {
    pub mesh_discovery: bool,
    pub auto: bool,
    pub web: WebAccessSettings,
}
impl Policy {
    pub fn read(path: &Path) -> AppResult<Self> {
        let raw = std::fs::read_to_string(path)?;
        let mut settings = toml::from_str::<crate::models::settings::AppSettings>(&raw)
            .map_err(|_| AppError::from("Invalid Web configuration"))?;
        settings.merge_missing_defaults();
        let background = settings.orchestrator.background;
        Ok(Self {
            mesh_discovery: background.effective().mesh_discovery,
            auto: !settings.orchestrator.desktop_is_host()
                && settings.terminal.daemon_enabled
                && background.web,
            web: settings.web_access,
        })
    }
}
