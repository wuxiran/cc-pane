//! 共享 MCP Server 生命周期管理服务
//!
//! 将无状态 MCP server 从 stdio 模式桥接为 HTTP 共享端点，
//! 由 CC-Panes 统一管理子进程的启动/停止/健康检查。

use super::process_guard::{self, ProcessGuard};
use super::shared_mcp_owner::{Operation, Ownership, Remote};
use crate::models::shared_mcp::{
    BridgeMode, SharedMcpConfig, SharedMcpRemote, SharedMcpServerConfig, SharedMcpServerInfo,
    SharedMcpServerStatus,
};
use crate::services::mcp_hub::HUB_SERVER_NAME;
use crate::utils::disk_follower::DiskFollower;
use crate::utils::AppPaths;
use cc_cli_adapters::discovery::{UserMcpConfig, UserMcpServer};
use cc_cli_adapters::mcp_file_injection::CCPANES_SERVER_NAME;
use cc_cli_adapters::no_window_command;
use std::collections::HashMap;
use std::net::TcpStream;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tracing::{debug, error, info, warn};

/// 单个共享 server 的运行时状态
struct ServerRuntime {
    /// 子进程句柄
    child: std::process::Child,
    /// stdio bridge 的 stdin 保持打开，避免 MCP server 收到 EOF 后退出。
    _stdin: Option<std::process::ChildStdin>,
    /// 把整棵进程树绑在本进程上：`child` 只是 npx / ssh 这一层，真正监听端口的
    /// mcp-proxy 和 MCP server 在它下面。只杀 `child` 会留下孤儿一直占着端口。
    guard: Option<ProcessGuard>,
    /// 重启计数
    restart_count: u32,
    /// 当前状态
    status: SharedMcpServerStatus,
}

type RunningChangedHook = Box<dyn Fn(HashMap<String, String>) + Send + Sync>;

/// 共享 MCP Server 管理服务
pub struct SharedMcpService {
    owner: Ownership,
    // A retired daemon instance remains referenced by old surfaces and terminal
    // services. It must never reacquire the lock, even after the desktop exits.
    revoked: AtomicBool,
    /// 配置文件路径
    config_path: PathBuf,
    /// 持久化配置
    config: Mutex<SharedMcpConfig>,
    /// 最近一次加载没能确认磁盘上的原文件已妥善保留（读失败，或解析失败且备份失败）时的原因。
    /// 非 None 时拒绝保存，避免用内存里的默认值覆盖用户真实配置；下次加载成功后清除。
    save_blocked: Mutex<Option<String>>,
    /// 运行中的 server（name → runtime）
    running: Mutex<HashMap<String, ServerRuntime>>,
    /// running 集合变化时的通知钩子（daemon 模式下用于把新表推给 daemon）。
    /// core 不依赖 tauri，所以只存闭包，由 app 侧注入。
    on_running_changed: Mutex<Option<RunningChangedHook>>,
    /// 健康检查线程是否在运行
    health_check_running: AtomicBool,
    /// 健康检查停止信号
    health_check_stop: Arc<AtomicBool>,
    /// 健康检查线程句柄，stop 时 unpark 让它不必等满一个检查间隔。
    health_check_thread: Mutex<Option<std::thread::Thread>>,
    /// 跟随磁盘（docs/123 K4）：daemon 宿主的只读实例；桌面为 `None`。
    disk_follower: Option<DiskFollower>,
}

/// Agent 自己配置文件里的一条 MCP（只读展示用）
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentMcpServer {
    pub name: String,
    /// 配了它的 Agent，如 `claude`、`codex`
    pub agents: Vec<String>,
    pub transport: String,
    pub command: Option<String>,
    pub args: Vec<String>,
    pub url: Option<String>,
    pub env_keys: Vec<String>,
}

/// 哪个 Agent 配了哪一条。读取与方言归一在各 adapter（docs/124 discovery）。
type AgentServer = (String, UserMcpServer);

/// CC-Panes 自己注入用的保留名：早期版本或其他实例可能把它留在用户级文件里，不算用户的 MCP。
fn is_ccpanes_server(name: &str) -> bool {
    name == CCPANES_SERVER_NAME || name == HUB_SERVER_NAME
}

/// 读出各 Agent 用户级配置里的 MCP。文件不存在算空；读不了或解析失败只跳过那一份并记日志。
fn read_agent_servers(configs: Vec<(String, UserMcpConfig)>) -> Vec<AgentServer> {
    let mut found = Vec::new();
    for (agent, config) in configs {
        let (servers, errors) = config.read();
        for error in errors {
            warn!(agent = %agent, "[shared-mcp] {}", error);
        }
        found.extend(
            servers
                .into_iter()
                .filter(|server| !is_ccpanes_server(&server.name))
                .map(|server| (agent.clone(), server)),
        );
    }
    found
}

/// 按名称合并；同名的第一条作展示，并记下所有配了它的 Agent。环境变量只留键名。
fn merge_agent_servers(found: Vec<AgentServer>) -> Vec<AgentMcpServer> {
    let mut merged: Vec<AgentMcpServer> = Vec::new();
    for (agent, server) in found {
        if let Some(existing) = merged.iter_mut().find(|item| item.name == server.name) {
            if !existing.agents.contains(&agent) {
                existing.agents.push(agent);
            }
            continue;
        }
        merged.push(AgentMcpServer {
            name: server.name,
            agents: vec![agent],
            transport: server.transport,
            command: server.command,
            args: server.args,
            url: server.url,
            env_keys: server.env.into_keys().collect(),
        });
    }
    merged.sort_by(|a, b| a.name.cmp(&b.name));
    merged
}

/// 把解析不了的配置文件改名为 `<name>.corrupt-<unix 秒>` 保留下来，返回备份路径。
/// 改名失败时退回复制；都失败返回 None（调用方据此阻止后续保存覆盖原文件）。
fn quarantine_corrupt_config(path: &std::path::Path) -> Option<PathBuf> {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or_default();
    let mut name = path.file_name()?.to_os_string();
    name.push(format!(".corrupt-{stamp}"));
    let mut backup = path.with_file_name(&name);
    let mut n = 1;
    while backup.exists() {
        let mut candidate = name.clone();
        candidate.push(format!("-{n}"));
        backup = path.with_file_name(candidate);
        n += 1;
    }
    if std::fs::rename(path, &backup).is_ok() || std::fs::copy(path, &backup).is_ok() {
        Some(backup)
    } else {
        None
    }
}

/// `load_config_from_path` 的结果。
struct LoadedConfig {
    /// `None`：读失败，调用方应保留已有的内存配置
    config: Option<SharedMcpConfig>,
    save_blocked: Option<String>,
}

impl SharedMcpService {
    fn ensure_not_revoked(&self) -> Result<(), String> {
        if self.revoked.load(Ordering::Acquire) {
            return Err("shared MCP daemon ownership has been revoked".into());
        }
        Ok(())
    }

    pub fn claim_processes(&self) -> Result<(), String> {
        let _serial = self.owner.serial.lock();
        self.ensure_not_revoked()?;
        if self.disk_follower.is_some() {
            return Err("read-only MCP follower".into());
        }
        self.owner.claim(&self.config_path)
    }

    pub fn owns_processes(&self) -> bool {
        !self.revoked.load(Ordering::Acquire) && self.owner.is_local()
    }

    /// Retire only this service's children. Keep the file lock through reaping
    /// and serialize with configuration writes and the entire health-check pass.
    pub fn revoke_daemon_ownership(&self) {
        let _serial = self.owner.serial.lock();
        if !self.owns_processes() {
            return;
        }
        self.revoked.store(true, Ordering::Release);
        self.stop_health_check();
        self.stop_local_children();
        self.owner.release();
    }

    /// After a daemon replacement only a process holding the OS lock can
    /// switch back to local writes. An old connection error never starts children.
    pub fn take_local_ownership(&self) -> Result<(), String> {
        if self.disk_follower.is_some() {
            return Err("read-only MCP follower".into());
        }
        let _serial = self.owner.serial.lock();
        self.ensure_not_revoked()?;
        self.owner.acquire_local(&self.config_path)?;
        self.load_config();
        Ok(())
    }

    pub fn use_daemon(&self, remote: Remote) -> Result<(), String> {
        let _serial = self.owner.serial.lock();
        self.ensure_not_revoked()?;
        self.owner.follow(remote)
    }

    pub fn new(app_paths: &AppPaths) -> Self {
        let config_path = app_paths.data_dir().join("shared-mcp.json");
        let loaded = Self::load_config_from_path(&config_path);

        Self {
            owner: Ownership::default(),
            revoked: AtomicBool::new(false),
            config_path,
            config: Mutex::new(loaded.config.unwrap_or_default()),
            save_blocked: Mutex::new(loaded.save_blocked),
            running: Mutex::new(HashMap::new()),
            on_running_changed: Mutex::new(None),
            health_check_running: AtomicBool::new(false),
            health_check_stop: Arc::new(AtomicBool::new(false)),
            health_check_thread: Mutex::new(None),
            disk_follower: None,
        }
    }

    /// daemon 编排宿主用的只读实例（docs/123 §8.4.7 K4）：[`Self::get_config`] 之前按文件
    /// 指纹重读，看得到桌面写进 `shared-mcp.json` 的改动。**只读、不动文件**：读失败或解析失败
    /// 时保留最后一份好配置，不像 [`Self::new`] 那样把坏文件隔离成备份（那是写者的事）；
    /// 同时拒绝保存。桌面不用它，行为不变。
    pub fn new_following_disk(app_paths: &AppPaths, interval: std::time::Duration) -> Self {
        let config_path = app_paths.data_dir().join("shared-mcp.json");
        let initial = Self::read_config_without_side_effects(&config_path);
        let disk_follower = Some(DiskFollower::new(config_path.clone(), interval));
        Self {
            owner: Ownership::default(),
            revoked: AtomicBool::new(false),
            config_path,
            config: Mutex::new(initial.unwrap_or_default()),
            save_blocked: Mutex::new(Some(
                "this shared MCP service only follows the file on disk".to_string(),
            )),
            running: Mutex::new(HashMap::new()),
            on_running_changed: Mutex::new(None),
            health_check_running: AtomicBool::new(false),
            health_check_stop: Arc::new(AtomicBool::new(false)),
            health_check_thread: Mutex::new(None),
            disk_follower,
        }
    }

    /// 只读、不改文件：不存在 → 默认值；读或解析失败 → `None`（调用方保留现有值）。
    fn read_config_without_side_effects(path: &std::path::Path) -> Option<SharedMcpConfig> {
        match std::fs::read_to_string(path) {
            Ok(content) => match serde_json::from_str(&content) {
                Ok(config) => Some(config),
                Err(error) => {
                    warn!(
                        "[shared-mcp] {} failed to parse ({}); keeping the last good config",
                        path.display(),
                        error
                    );
                    None
                }
            },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                Some(SharedMcpConfig::default())
            }
            Err(error) => {
                warn!(
                    "[shared-mcp] {} could not be read ({}); keeping the last good config",
                    path.display(),
                    error
                );
                None
            }
        }
    }

    // ========== 配置 CRUD ==========

    /// 加载配置。读失败时保留内存里的现有配置并进入「加载失败」状态（拒绝保存），
    /// 返回的是内存中的配置。
    pub fn load_config(&self) -> SharedMcpConfig {
        let _serial = self.owner.serial.lock();
        if self.revoked.load(Ordering::Acquire) {
            return self.get_config();
        }
        if self.disk_follower.is_some() {
            // 只读实例：不隔离、不改文件（见 [`Self::new_following_disk`]）。
            if let Some(config) = Self::read_config_without_side_effects(&self.config_path) {
                *self.config.lock().unwrap_or_else(|e| e.into_inner()) = config;
            }
            return self.get_config();
        }
        let loaded = Self::load_config_from_path(&self.config_path);
        *self.save_blocked.lock().unwrap_or_else(|e| e.into_inner()) = loaded.save_blocked;
        let mut guard = self.config.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(config) = loaded.config {
            *guard = config;
        }
        guard.clone()
    }

    /// 读文件：
    /// - 不存在 → 默认值，可保存；
    /// - 读失败（权限 / IO）→ 不动原文件、不隔离，`config = None`（调用方保留现有值），阻止保存；
    /// - 解析失败 → 隔离为 `.corrupt-*` 备份后用默认值；备份失败则阻止保存。
    fn load_config_from_path(path: &std::path::Path) -> LoadedConfig {
        match std::fs::read_to_string(path) {
            Ok(content) => match serde_json::from_str(&content) {
                Ok(config) => LoadedConfig {
                    config: Some(config),
                    save_blocked: None,
                },
                Err(e) => {
                    // 解析失败时先把原文件挪成备份再用默认值：否则下一次 save 会用默认值
                    // 覆盖用户真实的配置（截断写入、手改出错时尤其常见）。
                    match quarantine_corrupt_config(path) {
                        Some(backup) => {
                            error!(
                                "[shared-mcp] Failed to parse config {}: {}; using defaults, original kept at {}",
                                path.display(),
                                e,
                                backup.display()
                            );
                            LoadedConfig {
                                config: Some(SharedMcpConfig::default()),
                                save_blocked: None,
                            }
                        }
                        None => {
                            let reason = format!(
                                "Shared MCP config {} could not be parsed ({}) and could not be backed up; refusing to overwrite it",
                                path.display(),
                                e
                            );
                            error!("[shared-mcp] {reason}");
                            LoadedConfig {
                                config: Some(SharedMcpConfig::default()),
                                save_blocked: Some(reason),
                            }
                        }
                    }
                }
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => LoadedConfig {
                config: Some(SharedMcpConfig::default()),
                save_blocked: None,
            },
            Err(e) => {
                // 读失败（权限、IO）不代表文件坏了：不隔离、不覆盖，等下次加载成功。
                let reason = format!(
                    "Shared MCP config {} could not be read ({}); refusing to overwrite it until it loads",
                    path.display(),
                    e
                );
                error!("[shared-mcp] {reason}");
                LoadedConfig {
                    config: None,
                    save_blocked: Some(reason),
                }
            }
        }
    }

    /// 保存配置到磁盘。最近一次加载没能保住原文件时拒绝（见 `save_blocked`）。
    pub fn save_config(&self) -> Result<(), String> {
        let _serial = self.owner.serial.lock();
        self.ensure_not_revoked()?;
        if self.owner.remote().is_some() {
            return Err("shared MCP config is managed by the daemon".into());
        }

        if let Some(reason) = self
            .save_blocked
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
        {
            return Err(reason);
        }
        let config = self
            .config
            .lock()
            .map_err(|e| format!("Lock error: {}", e))?
            .clone();
        let json =
            serde_json::to_string_pretty(&config).map_err(|e| format!("Serialize error: {}", e))?;
        // 原子写（同目录临时文件 + fsync + rename），Unix 上权限 0600（含 env / headers 密钥）。
        crate::utils::atomic_file::write_atomic(&self.config_path, json)
            .map_err(|e| format!("Write error: {:#}", e))?;
        info!(
            "[shared-mcp] Config saved to {}",
            self.config_path.display()
        );
        Ok(())
    }

    /// 添加或更新一个 server 配置
    pub fn upsert_server(&self, name: &str, server: SharedMcpServerConfig) -> Result<(), String> {
        if let Some(remote) = self.owner.remote() {
            return remote(Operation::Upsert {
                name: name.into(),
                config: server,
            })
            .map(|_| ());
        }
        let _serial = self.owner.serial.lock();
        self.claim_processes()?;

        let involves_remote = {
            let mut config = self
                .config
                .lock()
                .map_err(|e| format!("Lock error: {}", e))?;
            let remote = server.remote.is_some();
            let previous = config.servers.insert(name.to_string(), server);
            remote || previous.is_some_and(|old| old.remote.is_some())
        };
        self.save_config()?;
        // 远程 MCP 不经过 start_server / stop_server，地址变化要在这里推给 daemon
        if involves_remote {
            self.notify_running_changed();
        }
        Ok(())
    }

    /// 原子导入一个 server（供一键导入）：在**同一把锁**内校验重名 + 在端口范围内找空位 +
    /// 插入，避免并发导入选到同一端口或都通过重名检查后覆盖。返回分配到的端口。
    /// `bridge_mode` 默认 McpProxy、`shared=false`（与既有导入语义一致）。
    pub fn add_imported_server(
        &self,
        name: &str,
        command: String,
        args: Vec<String>,
        env: std::collections::HashMap<String, String>,
    ) -> Result<u16, String> {
        if let Some(remote) = self.owner.remote() {
            return remote(Operation::Import {
                name: name.into(),
                command,
                args,
                env,
            })?
            .port
            .ok_or_else(|| "daemon returned no port".into());
        }
        let _serial = self.owner.serial.lock();
        self.claim_processes()?;

        let port = {
            let mut config = self
                .config
                .lock()
                .map_err(|e| format!("Lock error: {}", e))?;
            if config.servers.contains_key(name) {
                return Err(format!(
                    "已存在同名共享 MCP：{name}（如需更新请在资源中心操作）"
                ));
            }
            let used: std::collections::HashSet<u16> =
                config.servers.values().map(|s| s.port).collect();
            let port = (config.port_range_start..=config.port_range_end)
                .find(|p| !used.contains(p))
                .ok_or_else(|| {
                    format!(
                        "共享 MCP 端口已耗尽（{}-{}）",
                        config.port_range_start, config.port_range_end
                    )
                })?;
            config.servers.insert(
                name.to_string(),
                SharedMcpServerConfig {
                    command,
                    args,
                    env,
                    shared: false,
                    port,
                    bridge_mode: BridgeMode::McpProxy,
                    remote: None,
                },
            );
            port
        };
        self.save_config()?;
        Ok(port)
    }

    /// 删除一个 server 配置（先停止运行中的进程）
    pub fn remove_server(&self, name: &str) -> Result<(), String> {
        if let Some(remote) = self.owner.remote() {
            return remote(Operation::Remove { name: name.into() }).map(|_| ());
        }
        let _serial = self.owner.serial.lock();
        self.claim_processes()?;

        self.stop_server(name);
        let removed = {
            let mut config = self
                .config
                .lock()
                .map_err(|e| format!("Lock error: {}", e))?;
            config.servers.remove(name)
        };
        self.save_config()?;
        // 否则 daemon 手里还留着旧地址，新会话会继续连一个已删除的远程 MCP
        if removed.is_some_and(|old| old.remote.is_some()) {
            self.notify_running_changed();
        }
        Ok(())
    }

    /// 获取当前配置
    pub fn get_config(&self) -> SharedMcpConfig {
        if self.revoked.load(Ordering::Acquire) {
            return Self::read_config_without_side_effects(&self.config_path).unwrap_or_default();
        }
        if self.owner.remote().is_some() {
            if let Some(config) = Self::read_config_without_side_effects(&self.config_path) {
                return config;
            }
        }

        if let Some(follower) = &self.disk_follower {
            if follower.changed_since_last_look() {
                if let Some(config) = Self::read_config_without_side_effects(&self.config_path) {
                    *self.config.lock().unwrap_or_else(|e| e.into_inner()) = config;
                }
            }
        }
        self.config.lock().map(|g| g.clone()).unwrap_or_default()
    }

    /// 设置 running 集合变化通知回调。
    pub fn set_on_running_changed(
        &self,
        f: impl Fn(HashMap<String, String>) + Send + Sync + 'static,
    ) {
        if let Ok(mut callback) = self.on_running_changed.lock() {
            *callback = Some(Box::new(f));
        }
    }

    fn notify_running_changed(&self) {
        let urls = self.get_running_servers_urls();
        if let Ok(callback) = self.on_running_changed.lock() {
            if let Some(callback) = callback.as_ref() {
                callback(urls);
            }
        }
    }

    /// 更新全局配置（端口范围、健康检查间隔等）
    pub fn update_global_config(
        &self,
        port_range_start: u16,
        port_range_end: u16,
        health_check_interval_secs: u64,
        max_restarts: u32,
    ) -> Result<(), String> {
        if let Some(remote) = self.owner.remote() {
            return remote(Operation::Settings {
                start: port_range_start,
                end: port_range_end,
                interval: health_check_interval_secs,
                restarts: max_restarts,
            })
            .map(|_| ());
        }
        let _serial = self.owner.serial.lock();
        self.claim_processes()?;

        {
            let mut config = self
                .config
                .lock()
                .map_err(|e| format!("Lock error: {}", e))?;
            config.port_range_start = port_range_start;
            config.port_range_end = port_range_end;
            config.health_check_interval_secs = health_check_interval_secs;
            config.max_restarts = max_restarts;
        }
        self.save_config()
    }

    // ========== 进程生命周期 ==========

    /// 启动所有已启用共享的 server
    pub fn start_all(&self) {
        if self.owner.remote().is_some() {
            return;
        }
        if let Err(error) = self.claim_processes() {
            warn!(%error,"shared MCP startup skipped");
            return;
        }

        let config = self.get_config();
        let names: Vec<String> = config
            .servers
            .iter()
            .filter(|(_, s)| s.shared)
            .map(|(n, _)| n.clone())
            .collect();

        info!("[shared-mcp] Starting {} shared servers", names.len());
        for name in names {
            if let Err(e) = self.start_server(&name) {
                error!("[shared-mcp] Failed to start '{}': {}", name, e);
            }
        }
    }

    /// 停止所有运行中的 server
    pub fn stop_all(&self) {
        if self.owner.remote().is_some() {
            return;
        }
        let _serial = self.owner.serial.lock();

        self.stop_local_children();
    }

    fn stop_local_children(&self) {
        let names: Vec<String> = self
            .running
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .keys()
            .cloned()
            .collect();

        info!("[shared-mcp] Stopping {} shared servers", names.len());
        for name in names {
            self.stop_local_server(&name);
        }
    }

    /// 启动单个 server
    pub fn start_server(&self, name: &str) -> Result<(), String> {
        if let Some(remote) = self.owner.remote() {
            return remote(Operation::Start { name: name.into() }).map(|_| ());
        }
        let _serial = self.owner.serial.lock();
        self.claim_processes()?;

        // 已在跑就拒绝；但健康检查标成 Failed / 进程已退出的残留 runtime 要回收，
        // 否则用户手点「启动」永远得到 "already running"。
        if let Ok(mut running) = self.running.lock() {
            if let Some(runtime) = running.get_mut(name) {
                let dead = matches!(runtime.status, SharedMcpServerStatus::Failed { .. })
                    || matches!(runtime.child.try_wait(), Ok(Some(_)));
                if !dead {
                    return Err(format!("Server '{}' is already running", name));
                }
                if let Some(stale) = running.remove(name) {
                    retire(stale);
                }
            }
        }

        let config = self.get_config();
        let server_config = config
            .servers
            .get(name)
            .ok_or_else(|| format!("Server '{}' not found in config", name))?
            .clone();

        // 远程 MCP 没有本地进程，启动档开了就能注入
        if server_config.remote.is_some() {
            return Ok(());
        }

        // 上次（崩溃 / 旧版本）留下的同一个 server 还占着端口：确认是它再清掉，否则新进程起不来
        super::shared_mcp_leftover::reclaim(name, &server_config);

        let (child, stdin, guard) = self.spawn_server_process(name, &server_config)?;
        let pid = child.id();

        info!(
            "[shared-mcp] Started '{}' (pid={}, port={})",
            name, pid, server_config.port
        );

        if let Ok(mut running) = self.running.lock() {
            running.insert(
                name.to_string(),
                ServerRuntime {
                    child,
                    _stdin: stdin,
                    guard,
                    restart_count: 0,
                    status: SharedMcpServerStatus::Running,
                },
            );
        }

        self.notify_running_changed();

        Ok(())
    }

    /// 停止单个 server
    pub fn stop_server(&self, name: &str) {
        if let Err(error) = self.try_stop_server(name) {
            warn!(%error,"shared MCP stop failed");
        }
    }

    pub fn try_stop_server(&self, name: &str) -> Result<(), String> {
        if let Some(remote) = self.owner.remote() {
            return remote(Operation::Stop { name: name.into() }).map(|_| ());
        }
        let _serial = self.owner.serial.lock();
        self.claim_processes()?;
        self.stop_local_server(name);
        Ok(())
    }

    fn stop_local_server(&self, name: &str) {
        let runtime = self
            .running
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .remove(name);
        if let Some(runtime) = runtime {
            let pid = runtime.child.id();
            retire(runtime);
            info!("[shared-mcp] Stopped '{}' (pid={})", name, pid);
            self.notify_running_changed();
        }
    }

    /// 重启单个 server
    pub fn restart_server(&self, name: &str) -> Result<(), String> {
        if let Some(remote) = self.owner.remote() {
            return remote(Operation::Restart { name: name.into() }).map(|_| ());
        }
        let _serial = self.owner.serial.lock();
        self.claim_processes()?;

        self.stop_server(name);
        self.start_server(name)
    }

    /// 获取所有 server 的运行时信息
    pub fn get_all_status(&self) -> Vec<SharedMcpServerInfo> {
        // A hub from the old term must not route to cached local or remote targets.
        if self.revoked.load(Ordering::Acquire) {
            return Vec::new();
        }
        let owner = self
            .owner
            .remote()
            .map(|remote| remote(Operation::Status))
            .transpose();
        let config = self.get_config();
        let running = self.running.lock().ok();

        config
            .servers
            .iter()
            .map(|(name, server_config)| {
                if let Some(remote) = &server_config.remote {
                    return SharedMcpServerInfo {
                        name: name.clone(),
                        config: server_config.clone(),
                        status: if server_config.shared {
                            SharedMcpServerStatus::Running
                        } else {
                            SharedMcpServerStatus::Stopped
                        },
                        pid: None,
                        url: Some(remote.url.clone()),
                        restart_count: 0,
                    };
                }

                let (status, pid, restart_count) = if let Err(error) = &owner {
                    (
                        SharedMcpServerStatus::Failed {
                            message: error.clone(),
                        },
                        None,
                        0,
                    )
                } else if let Some(meta) = owner
                    .as_ref()
                    .ok()
                    .and_then(|r| r.as_ref())
                    .and_then(|r| r.servers.get(name))
                {
                    (meta.status.clone(), meta.pid, meta.restarts)
                } else {
                    running
                        .as_ref()
                        .and_then(|r| r.get(name))
                        .map(|rt| (rt.status.clone(), Some(rt.child.id()), rt.restart_count))
                        .unwrap_or((SharedMcpServerStatus::Stopped, None, 0))
                };

                let url = if status == SharedMcpServerStatus::Running {
                    Some(format!("http://127.0.0.1:{}/mcp", server_config.port))
                } else {
                    None
                };

                SharedMcpServerInfo {
                    name: name.clone(),
                    config: server_config.clone(),
                    status,
                    pid,
                    url,
                    restart_count,
                }
            })
            .collect()
    }

    /// 获取所有运行中 server 的 URL 映射（name → url）
    /// 用于注入到 CliAdapterContext
    pub fn get_running_servers_urls(&self) -> HashMap<String, String> {
        if self.revoked.load(Ordering::Acquire) {
            return HashMap::new();
        }
        if self.owner.remote().is_some() {
            return self
                .get_all_status()
                .into_iter()
                .filter(|server| {
                    server.status == SharedMcpServerStatus::Running && server.config.shared
                })
                .filter_map(|server| server.url.map(|url| (server.name, url)))
                .collect();
        }

        let config = self.get_config();
        let running = self.running.lock().ok();

        let mut urls: HashMap<String, String> = config
            .servers
            .iter()
            .filter(|(_, server)| server.shared)
            .filter_map(|(name, server)| Some((name.clone(), server.remote.as_ref()?.url.clone())))
            .collect();
        if let Some(ref running) = running {
            for (name, server_config) in &config.servers {
                if server_config.remote.is_some() {
                    continue;
                }
                // 只注入状态确为 Running 的 server：熔断/失败的死进程仍留在
                // running map 里供 UI 展示，仅凭 contains_key 会把死端点
                // 注入新会话。
                let is_running = running
                    .get(name)
                    .is_some_and(|rt| rt.status == SharedMcpServerStatus::Running);
                if server_config.shared && is_running {
                    urls.insert(
                        name.clone(),
                        format!("http://127.0.0.1:{}/mcp", server_config.port),
                    );
                }
            }
        }
        urls
    }

    // ========== 健康检查 ==========

    /// 启动后台健康检查线程
    pub fn start_health_check(self: &Arc<Self>) {
        let _serial = self.owner.serial.lock();
        if self.owner.remote().is_some() || self.claim_processes().is_err() {
            return;
        }

        if self.health_check_running.load(Ordering::SeqCst) {
            return;
        }
        self.health_check_running.store(true, Ordering::SeqCst);
        self.health_check_stop.store(false, Ordering::SeqCst);

        let svc = Arc::clone(self);
        let stop = Arc::clone(&self.health_check_stop);

        let handle = std::thread::Builder::new()
            .name("shared-mcp-health".into())
            .spawn(move || {
                info!("[shared-mcp] Health check thread started");
                loop {
                    let interval = svc
                        .config
                        .lock()
                        .map(|c| c.health_check_interval_secs)
                        .unwrap_or(30);

                    // 整段 park 到下次检查，stop_health_check 用 unpark 立即叫醒；
                    // park_timeout 可能提前返回，所以按截止时间循环。
                    let deadline = Instant::now() + Duration::from_secs(interval);
                    loop {
                        if stop.load(Ordering::SeqCst) {
                            info!("[shared-mcp] Health check thread stopping");
                            svc.health_check_running.store(false, Ordering::SeqCst);
                            return;
                        }
                        let now = Instant::now();
                        if now >= deadline {
                            break;
                        }
                        std::thread::park_timeout(deadline - now);
                    }

                    svc.run_health_check();
                }
            })
            .ok();
        if let Some(handle) = handle {
            *self
                .health_check_thread
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = Some(handle.thread().clone());
        }
    }

    /// 停止健康检查线程
    pub fn stop_health_check(&self) {
        self.health_check_stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self
            .health_check_thread
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        {
            thread.unpark();
        }
    }

    /// 执行一次健康检查
    fn run_health_check(&self) {
        let _serial = self.owner.serial.lock();
        if self.health_check_stop.load(Ordering::Acquire) {
            return;
        }
        let config = self.get_config();
        let max_restarts = config.max_restarts;

        let mut to_restart: Vec<String> = Vec::new();

        if let Ok(mut running) = self.running.lock() {
            for (name, runtime) in running.iter_mut() {
                // 熔断：超过最大重启次数且已标记 Failed 的 server 不再反复
                // try_wait / 刷日志（此前每个健康检查周期都会对尸体进程重复
                // 记 WARN+ERROR，永不停止）。状态保留供 UI 展示；手动 restart
                // 会重建 runtime 并清零计数，自动解除熔断。
                if runtime.restart_count >= max_restarts
                    && matches!(runtime.status, SharedMcpServerStatus::Failed { .. })
                {
                    continue;
                }
                // 检查进程是否还活着
                match runtime.child.try_wait() {
                    Ok(Some(exit_status)) => {
                        // 进程已退出
                        warn!(
                            "[shared-mcp] '{}' exited with status: {:?}",
                            name, exit_status
                        );
                        if runtime.restart_count < max_restarts {
                            runtime.status = SharedMcpServerStatus::Failed {
                                message: format!("Exited: {:?}", exit_status),
                            };
                            to_restart.push(name.clone());
                        } else {
                            runtime.status = SharedMcpServerStatus::Failed {
                                message: format!(
                                    "Exited: {:?}; exceeded max restarts ({}), auto-restart stopped",
                                    exit_status, max_restarts
                                ),
                            };
                            error!(
                                "[shared-mcp] '{}' exceeded max restarts ({}), auto-restart stopped until manual restart",
                                name, max_restarts
                            );
                        }
                    }
                    Ok(None) => {
                        // 进程仍在运行，检查端口是否可达
                        if let Some(server_config) = config.servers.get(name) {
                            let addr = format!("127.0.0.1:{}", server_config.port);
                            if let Ok(addr) = addr.parse() {
                                if TcpStream::connect_timeout(&addr, Duration::from_millis(500))
                                    .is_err()
                                {
                                    debug!(
                                        "[shared-mcp] '{}' process alive but port {} not reachable",
                                        name, server_config.port
                                    );
                                }
                            }
                        }
                    }
                    Err(e) => {
                        warn!("[shared-mcp] '{}' try_wait error: {}", name, e);
                    }
                }
            }
        }

        // 重启崩溃的 server
        for name in to_restart {
            // 先移除旧的 runtime
            let removed = self.running.lock().ok().and_then(|mut r| r.remove(&name));
            let prev_restart_count = removed.as_ref().map(|rt| rt.restart_count).unwrap_or(0);
            // 领头进程退了，下面的孙子进程可能还占着端口
            if let Some(runtime) = removed {
                retire(runtime);
            }

            info!(
                "[shared-mcp] Restarting '{}' (attempt {})",
                name,
                prev_restart_count + 1
            );

            match self.start_server(&name) {
                Ok(()) => {
                    // 更新重启计数
                    if let Ok(mut running) = self.running.lock() {
                        if let Some(runtime) = running.get_mut(&name) {
                            runtime.restart_count = prev_restart_count + 1;
                        }
                    }
                }
                Err(e) => {
                    error!("[shared-mcp] Restart '{}' failed: {}", name, e);
                }
            }
        }

        self.notify_running_changed();
    }

    // ========== 导入 ==========

    fn agent_servers(&self) -> Vec<AgentServer> {
        let data_dir = self
            .config_path
            .parent()
            .unwrap_or(std::path::Path::new(""));
        let (configs, unsupported) = cc_cli_adapters::builtin_registry().user_mcp_configs(data_dir);
        debug!(
            "[shared-mcp] no readable user MCP config for: {}",
            unsupported.join(", ")
        );
        read_agent_servers(configs)
    }

    /// 只读列出 Agent 配置里还没进资源库的 MCP；环境变量不会送到前端。
    pub fn list_agent_servers(&self) -> Result<Vec<AgentMcpServer>, String> {
        let library = self.get_config();
        let found = self
            .agent_servers()
            .into_iter()
            .filter(|(_, server)| !library.servers.contains_key(&server.name))
            .collect();
        Ok(merge_agent_servers(found))
    }

    /// 把 Agent 配置里的一条 MCP 导入共享层，不改动 Agent 的配置文件。
    pub fn import_agent_server(&self, name: &str) -> Result<(), String> {
        let (_, server) = self
            .agent_servers()
            .into_iter()
            .find(|(_, candidate)| candidate.name == name)
            .ok_or_else(|| format!("Agent config has no MCP named '{}'", name))?;
        if server.url.is_none() && server.command.is_none() {
            return Err(format!("MCP '{}' has neither a command nor a URL", name));
        }
        let remote = server.url.map(|url| SharedMcpRemote {
            url,
            transport: server.transport,
            headers: server.headers.into_iter().collect(),
        });
        let config = self.get_config();
        if config.servers.contains_key(name) {
            return Err(format!("Shared MCP '{}' already exists", name));
        }
        let port = if remote.is_some() {
            0
        } else {
            let used: std::collections::HashSet<u16> =
                config.servers.values().map(|s| s.port).collect();
            (config.port_range_start..=config.port_range_end)
                .find(|port| !used.contains(port))
                .ok_or("No free shared MCP port")?
        };
        self.upsert_server(
            name,
            SharedMcpServerConfig {
                command: server.command.unwrap_or_default(),
                args: server.args,
                env: server.env.into_iter().collect(),
                shared: true,
                port,
                bridge_mode: BridgeMode::default(),
                remote,
            },
        )
    }

    /// 从 ~/.claude.json 的 mcpServers 导入
    pub fn import_from_claude_json(&self) -> Result<Vec<String>, String> {
        let claude_json_path = cc_cli_adapters::builtin_registry()
            .get("claude")
            .and_then(|adapter| adapter.user_mcp_config(std::path::Path::new("")))
            .and_then(|config| config.paths.into_iter().next())
            .ok_or("Cannot determine home directory")?;
        let content = std::fs::read_to_string(&claude_json_path)
            .map_err(|e| format!("Failed to read ~/.claude.json: {}", e))?;
        let parsed: serde_json::Value = serde_json::from_str(&content)
            .map_err(|e| format!("Failed to parse ~/.claude.json: {}", e))?;

        let mcp_servers = parsed
            .get("mcpServers")
            .and_then(|v| v.as_object())
            .ok_or("No mcpServers found in ~/.claude.json")?;

        let mut next_port = {
            let config = self.get_config();
            // 从当前已用端口的最大值 +1 开始分配
            let max_used = config
                .servers
                .values()
                .map(|s| s.port)
                .max()
                .unwrap_or(config.port_range_start.saturating_sub(1));
            max_used + 1
        };

        let mut imported = Vec::new();

        for (name, value) in mcp_servers {
            // 跳过非 stdio 类型（已经是 http 的）
            let server_type = value
                .get("type")
                .and_then(|v| v.as_str())
                .unwrap_or("stdio");
            if server_type != "stdio" {
                debug!("[shared-mcp] Skipping '{}' (type={})", name, server_type);
                continue;
            }

            // 跳过已存在的
            if self.get_config().servers.contains_key(name) {
                debug!("[shared-mcp] Skipping '{}' (already configured)", name);
                continue;
            }

            let command = value
                .get("command")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let args: Vec<String> = value
                .get("args")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|v| v.as_str().map(|s| s.to_string()))
                        .collect()
                })
                .unwrap_or_default();
            let env: HashMap<String, String> = value
                .get("env")
                .and_then(|v| v.as_object())
                .map(|obj| {
                    obj.iter()
                        .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string())))
                        .collect()
                })
                .unwrap_or_default();

            if command.is_empty() {
                continue;
            }

            let server = SharedMcpServerConfig {
                command,
                args,
                env,
                shared: false, // 导入后默认不启用，需手动开启
                port: next_port,
                bridge_mode: BridgeMode::McpProxy,
                remote: None,
            };

            if let Err(e) = self.upsert_server(name, server) {
                warn!("[shared-mcp] Failed to import '{}': {}", name, e);
                continue;
            }

            imported.push(name.clone());
            next_port += 1;
        }

        info!(
            "[shared-mcp] Imported {} servers from ~/.claude.json",
            imported.len()
        );
        Ok(imported)
    }

    // ========== 内部工具 ==========

    fn build_mcp_proxy_invocation(config: &SharedMcpServerConfig) -> (String, Vec<String>) {
        let mut proxy_args = vec![
            "-y".to_string(),
            "mcp-proxy".to_string(),
            "--port".to_string(),
            config.port.to_string(),
            "--".to_string(),
            config.command.clone(),
        ];
        proxy_args.extend(config.args.iter().cloned());

        #[cfg(windows)]
        {
            let mut args = vec!["/c".to_string(), "npx".to_string()];
            args.extend(proxy_args);
            (
                std::env::var("ComSpec").unwrap_or_else(|_| "cmd".to_string()),
                args,
            )
        }

        #[cfg(not(windows))]
        {
            ("npx".to_string(), proxy_args)
        }
    }

    /// 启动 server 子进程
    fn spawn_server_process(
        &self,
        name: &str,
        config: &SharedMcpServerConfig,
    ) -> Result<Spawned, String> {
        let (command, args) = match config.bridge_mode {
            BridgeMode::McpProxy => Self::build_mcp_proxy_invocation(config),
            BridgeMode::NativeHttp => {
                // 直接启动，通过环境变量设置 HTTP 模式
                (config.command.clone(), config.args.clone())
            }
        };

        self.spawn_server_process_with_invocation(name, config, &command, &args)
    }

    fn spawn_server_process_with_invocation(
        &self,
        name: &str,
        config: &SharedMcpServerConfig,
        command: &str,
        args: &[String],
    ) -> Result<Spawned, String> {
        let mut cmd = no_window_command(command);
        process_guard::configure_command(&mut cmd);
        let stdin = match config.bridge_mode {
            BridgeMode::McpProxy => std::process::Stdio::piped(),
            BridgeMode::NativeHttp => std::process::Stdio::null(),
        };
        cmd.args(args)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .stdin(stdin);

        // 注入原始环境变量
        for (key, value) in &config.env {
            cmd.env(key, value);
        }

        // native-http 模式额外注入 MODE 和 PORT
        if config.bridge_mode == BridgeMode::NativeHttp {
            cmd.env("MODE", "http");
            cmd.env("PORT", config.port.to_string());
        }

        let mut child = cmd
            .spawn()
            .map_err(|e| format!("Failed to spawn '{}': {}", name, e))?;
        // 绑不上就不能放它跑：没人管的进程树会活过宿主、一直占着端口
        let guard = match ProcessGuard::attach(&child) {
            Ok(guard) => guard,
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("Failed to guard '{}': {}", name, error));
            }
        };
        let stdin = match config.bridge_mode {
            BridgeMode::McpProxy => match child.stdin.take() {
                Some(stdin) => Some(stdin),
                None => {
                    guard.force_kill(&mut child);
                    let _ = child.wait();
                    return Err(format!("Failed to capture stdin for '{}'", name));
                }
            },
            BridgeMode::NativeHttp => None,
        };

        Ok((child, stdin, Some(guard)))
    }
}

/// 子进程、保持打开的 stdin、进程树守卫。
type Spawned = (
    std::process::Child,
    Option<std::process::ChildStdin>,
    Option<ProcessGuard>,
);

/// 结束一个 server 的整棵进程树：先请求退出，宽限期内没退就强杀，最后不管领头进程
/// 退没退都再扫一遍整组（领头的 npx 可能先退出，孙子进程还在）。
fn retire(mut runtime: ServerRuntime) {
    const GRACE: Duration = Duration::from_millis(1500);
    let Some(guard) = runtime.guard.take() else {
        let _ = runtime.child.kill();
        let _ = runtime.child.wait();
        return;
    };
    guard.request_terminate(&mut runtime.child);
    let deadline = Instant::now() + GRACE;
    while Instant::now() < deadline {
        if matches!(runtime.child.try_wait(), Ok(Some(_))) {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    guard.force_kill(&mut runtime.child);
    let _ = runtime.child.wait();
}

impl Drop for SharedMcpService {
    fn drop(&mut self) {
        self.stop_health_check();
        // 清理所有子进程（连同孙子进程）
        let runtimes: Vec<(String, ServerRuntime)> = self
            .running
            .lock()
            .map(|mut running| running.drain().collect())
            .unwrap_or_default();
        for (name, runtime) in runtimes {
            let pid = runtime.child.id();
            retire(runtime);
            debug!("[shared-mcp] Cleaned up '{}' (pid={})", name, pid);
        }
    }
}

#[cfg(test)]
#[path = "shared_mcp_service_tests.rs"]
mod tests;
