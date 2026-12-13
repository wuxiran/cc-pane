#![cfg_attr(not(windows), allow(dead_code))]

#[cfg(windows)]
use super::cached_which;
use super::TerminalService;
use crate::models::{CliTool, WslLaunchInfo};
#[cfg(windows)]
use crate::services::default_skill_service::BUNDLED_NAMESPACE;
#[cfg(any(windows, test))]
use crate::services::default_skill_service::VERSION_FILE_NAME;
#[cfg(windows)]
use crate::services::DefaultSkillService;
use anyhow::{anyhow, Result};
use std::collections::HashMap;
use std::path::Path;
use std::path::PathBuf;
#[cfg(windows)]
use tracing::{info, warn};

/// 工作空间层里能进 WSL 会话的那部分（docs/98）：
/// - `mcp_http_servers`：工作空间 / 项目 `mcp.json` 里的 **HTTP** 型条目（name → url），
///   stdio 条目是宿主命令，进不了 guest，已在上游过滤掉；启动档的 allowed 过滤也已应用。
/// - `claude_plugin_dirs`：内置 + 工作空间 skill 根目录的 `/mnt/...` 路径，Claude 走 `--plugin-dir`。
/// - `codex_workspace_skills`：工作空间下每个 skill 目录 → `(WSL 内链接名, /mnt 目标)`，
///   Codex 在 `$CODEX_HOME/skills` 下建符号链接（内置 skill 仍走既有的拷贝同步）。
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct WslWorkspaceInjection {
    pub mcp_http_servers: Vec<(String, String)>,
    pub claude_plugin_dirs: Vec<String>,
    pub codex_workspace_skills: Vec<(String, String)>,
    /// 用来清理本工作空间旧链接的前缀（`ccpanes-ws-<slug>-`）
    pub codex_workspace_link_prefix: Option<String>,
    /// 启动档要求「只用选中的 MCP」（docs/110 批 3/4）：Claude 在 WSL 里同样加 `--strict-mcp-config`。
    pub isolate_mcp: bool,
}

impl WslWorkspaceInjection {
    pub(super) fn build(
        workspace_mcp_servers: &std::collections::BTreeMap<String, serde_json::Value>,
        allowed_mcp_server_ids: &[String],
        disable_unlisted_mcp_servers: bool,
        host_skill_mount_paths: &[String],
        workspace_skill_root: Option<&Path>,
        workspace_name: Option<&str>,
    ) -> Self {
        let mcp_http_servers = workspace_mcp_servers
            .iter()
            .filter(|(name, _)| {
                !disable_unlisted_mcp_servers || allowed_mcp_server_ids.iter().any(|id| id == *name)
            })
            .filter_map(|(name, config)| {
                config
                    .get("url")
                    .and_then(|url| url.as_str())
                    .map(|url| (name.clone(), url.to_string()))
            })
            .collect();
        let claude_plugin_dirs: Vec<String> = host_skill_mount_paths
            .iter()
            .filter_map(|path| windows_path_to_wsl(Path::new(path)))
            .collect();

        // 工作空间根没在挂载列表里（启动档关了、目录为空）就不建链接
        let workspace_mounted = workspace_skill_root
            .map(|root| {
                host_skill_mount_paths
                    .iter()
                    .any(|path| Path::new(path) == root)
            })
            .unwrap_or(false);
        let slug = workspace_name.map(codex_workspace_slug);
        let codex_workspace_link_prefix = slug.as_ref().map(|slug| format!("ccpanes-ws-{slug}-"));
        let codex_workspace_skills = match (
            workspace_mounted,
            workspace_skill_root,
            &codex_workspace_link_prefix,
        ) {
            (true, Some(root), Some(prefix)) => list_workspace_skill_dirs(root)
                .into_iter()
                .filter_map(|dir| {
                    let target = windows_path_to_wsl(&dir)?;
                    let name = dir.file_name()?.to_str()?.to_string();
                    Some((format!("{prefix}{name}"), target))
                })
                .collect(),
            _ => Vec::new(),
        };
        Self {
            mcp_http_servers,
            claude_plugin_dirs,
            codex_workspace_skills,
            codex_workspace_link_prefix,
            isolate_mcp: disable_unlisted_mcp_servers,
        }
    }
}

fn fnv1a32(bytes: &[u8]) -> u32 {
    let mut hash: u32 = 0x811c9dc5;
    for byte in bytes {
        hash ^= u32::from(*byte);
        hash = hash.wrapping_mul(0x01000193);
    }
    hash
}

/// 工作空间名 → 只含 `[a-z0-9-]` 的短 slug，做 Codex 链接名前缀。
fn codex_workspace_slug(name: &str) -> String {
    let mut slug = String::new();
    let mut last_dash = false;
    for ch in name.chars() {
        let mapped = if ch.is_ascii_alphanumeric() {
            Some(ch.to_ascii_lowercase())
        } else if ch == '-' || ch == '_' || ch.is_whitespace() {
            Some('-')
        } else {
            None
        };
        match mapped {
            Some('-') if last_dash || slug.is_empty() => {}
            Some(c) => {
                last_dash = c == '-';
                slug.push(c);
            }
            None => {}
        }
    }
    let slug = slug.trim_end_matches('-').to_string();
    if slug.is_empty() {
        // Non-ASCII names (e.g. 化工平台) would otherwise all become "workspace"
        // and share one Codex skill-link prefix.
        format!("u{hash:08x}", hash = fnv1a32(name.as_bytes()))
    } else {
        slug
    }
}

/// `<root>/skills/<dir>/SKILL.md` 或 `<root>/<dir>/SKILL.md` 两种布局都认。
fn list_workspace_skill_dirs(root: &Path) -> Vec<PathBuf> {
    let candidates = [root.join("skills"), root.to_path_buf()];
    let mut dirs = Vec::new();
    for base in candidates {
        let Ok(entries) = std::fs::read_dir(&base) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() && path.join("SKILL.md").is_file() {
                dirs.push(path);
            }
        }
        if !dirs.is_empty() {
            break;
        }
    }
    dirs.sort();
    dirs
}

/// 在 `$CODEX_HOME/skills` 下把工作空间 skill 目录链接进来；先清掉本工作空间前缀下失效的旧链接。
/// 只碰符号链接，用户自建的真实目录一律不动。
#[cfg(windows)]
fn build_wsl_codex_workspace_skill_link_prelude(
    prefix: &str,
    links: &[(String, String)],
) -> Vec<String> {
    let mut commands = vec![
        "CCPANES_WSL_CODEX_SKILLS=\"${CODEX_HOME:-$HOME/.codex}/skills\"".to_string(),
        "mkdir -p \"$CCPANES_WSL_CODEX_SKILLS\"".to_string(),
        format!(
            "for CCPANES_WS_LINK in \"$CCPANES_WSL_CODEX_SKILLS\"/{}*; do if [ -L \"$CCPANES_WS_LINK\" ] && [ ! -e \"$CCPANES_WS_LINK\" ]; then rm -f -- \"$CCPANES_WS_LINK\"; fi; done",
            shell_escape_posix(prefix)
        ),
    ];
    for (name, target) in links {
        commands.push(format!(
            "if [ ! -e \"$CCPANES_WSL_CODEX_SKILLS\"/{name} ] || [ -L \"$CCPANES_WSL_CODEX_SKILLS\"/{name} ]; then ln -sfn {target} \"$CCPANES_WSL_CODEX_SKILLS\"/{name}; fi",
            name = shell_escape_posix(name),
            target = shell_escape_posix(target),
        ));
    }
    commands
}

/// 探活结果缓存 TTL：宿主网络拓扑短期内稳定，5 分钟内复用结果，
/// 避免每次 create_session 都冷跑一次 wsl.exe（daemon 模式下这是 2s 超时的主要推手）。
#[cfg(windows)]
const WSL_HOST_PROBE_CACHE_TTL: std::time::Duration = std::time::Duration::from_secs(300);
#[cfg(windows)]
static WSL_HOST_PROBE_CACHE: std::sync::OnceLock<WslHostProbeCache> = std::sync::OnceLock::new();

/// WSL→Windows 宿主探活结果缓存（进程级）。key 带 port 是因为 orchestrator
/// 端口随宿主 app 重启变化，而 daemon 进程存活期可能跨越宿主重启。
/// 只缓存探活**成功**的结果；失败/回退不缓存，下次仍会重试。
pub(super) struct WslHostProbeCache {
    entries: std::sync::Mutex<HashMap<(String, u16), (String, std::time::Instant)>>,
}

impl WslHostProbeCache {
    pub(super) fn new() -> Self {
        Self {
            entries: std::sync::Mutex::new(HashMap::new()),
        }
    }

    pub(super) fn get_or_probe(
        &self,
        distro: &str,
        port: u16,
        ttl: std::time::Duration,
        probe: impl FnOnce() -> Option<String>,
    ) -> Option<String> {
        let key = (distro.to_string(), port);
        if let Ok(entries) = self.entries.lock() {
            if let Some((host, at)) = entries.get(&key) {
                if at.elapsed() < ttl {
                    return Some(host.clone());
                }
            }
        }
        let host = probe()?;
        if let Ok(mut entries) = self.entries.lock() {
            entries.insert(key, (host.clone(), std::time::Instant::now()));
        }
        Some(host)
    }
}

/// WSL 发行版里 `systemd --user` 的可用性（W6）。只有 `Available` 才能用
/// `systemd-run --user --scope` 给会话建 cgroup；其余一律回退 `nice -n 10` 并把原因上状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum WslSystemdScope {
    Available,
    /// 发行版里没有 systemctl（WSL 默认不启 systemd，需 `/etc/wsl.conf` 的 `systemd=true`）。
    NoSystemd,
    /// 有 systemd 但用户实例不在线（`is-system-running` 报 offline / 连不上 bus）。
    NoUserManager,
    Error(String),
}

impl WslSystemdScope {
    pub(super) fn is_available(&self) -> bool {
        matches!(self, Self::Available)
    }

    /// 回退 `nice` 时上报到 `resource_policy` 的降级原因。统一以 "no systemd user manager" 开头，
    /// 前端 / 日志按这个前缀识别。
    pub(super) fn degraded_reason(&self) -> String {
        let detail = match self {
            Self::Available => return String::new(),
            Self::NoSystemd => "systemd not enabled in distro".to_string(),
            Self::NoUserManager => "user instance offline".to_string(),
            Self::Error(error) => format!("probe failed: {error}"),
        };
        format!("no systemd user manager ({detail}); using nice -n 10")
    }
}

/// 探测脚本：没有 `$(...)`（wsl.exe argv 会把命令替换静默搅坏）。
/// 输出一行：`running`/`degraded`/… = 可用；`ccpanes-no-systemd` = 没装；其余 = 用户实例不在线。
pub(super) const WSL_SYSTEMD_PROBE_SCRIPT: &str = "if command -v systemctl >/dev/null 2>&1; then systemctl --user is-system-running 2>/dev/null || echo ccpanes-offline; else echo ccpanes-no-systemd; fi";

pub(super) fn parse_systemd_scope_probe(output: Option<&str>) -> WslSystemdScope {
    let Some(output) = output else {
        return WslSystemdScope::Error("probe timed out".to_string());
    };
    let first = output.lines().map(str::trim).find(|line| !line.is_empty());
    match first {
        None => WslSystemdScope::NoUserManager,
        Some("ccpanes-no-systemd") => WslSystemdScope::NoSystemd,
        // `is-system-running` 在 degraded（有单元失败）时退出码非零但管理器照常工作。
        Some("running") | Some("degraded") | Some("starting") | Some("initializing")
        | Some("maintenance") => WslSystemdScope::Available,
        Some(_) => WslSystemdScope::NoUserManager,
    }
}

/// 探测缓存 TTL：可用结果 10 min（发行版配置不会频繁变）；**不可用只缓存 60 s**——
/// 用户刚在 wsl.conf 开了 systemd 并重启发行版，下一分钟内新会话就该用上 scope。
pub(super) const WSL_SCOPE_PROBE_POSITIVE_TTL: std::time::Duration =
    std::time::Duration::from_secs(600);
pub(super) const WSL_SCOPE_PROBE_NEGATIVE_TTL: std::time::Duration =
    std::time::Duration::from_secs(60);

/// systemd 探测结果缓存（进程级，按发行版）。照 [`WslHostProbeCache`]，但正负 TTL 不同。
pub(super) struct WslScopeProbeCache {
    entries: std::sync::Mutex<HashMap<String, (WslSystemdScope, std::time::Instant)>>,
}

impl WslScopeProbeCache {
    pub(super) fn new() -> Self {
        Self {
            entries: std::sync::Mutex::new(HashMap::new()),
        }
    }

    pub(super) fn get_or_probe_at(
        &self,
        distro: &str,
        now: std::time::Instant,
        probe: impl FnOnce() -> WslSystemdScope,
    ) -> WslSystemdScope {
        if let Ok(entries) = self.entries.lock() {
            if let Some((scope, at)) = entries.get(distro) {
                let ttl = if scope.is_available() {
                    WSL_SCOPE_PROBE_POSITIVE_TTL
                } else {
                    WSL_SCOPE_PROBE_NEGATIVE_TTL
                };
                if now.duration_since(*at) < ttl {
                    return scope.clone();
                }
            }
        }
        let scope = probe();
        if let Ok(mut entries) = self.entries.lock() {
            entries.insert(distro.to_string(), (scope.clone(), now));
        }
        scope
    }
}

#[cfg(windows)]
static WSL_SCOPE_PROBE_CACHE: std::sync::OnceLock<WslScopeProbeCache> = std::sync::OnceLock::new();

/// `systemctl --user is-system-running`，3 s 超时，经缓存。
#[cfg(windows)]
pub(super) fn probe_wsl_systemd_scope(wsl_path: &Path, distro: &str) -> WslSystemdScope {
    WSL_SCOPE_PROBE_CACHE
        .get_or_init(WslScopeProbeCache::new)
        .get_or_probe_at(distro, std::time::Instant::now(), || {
            let args = vec![
                "-d".to_string(),
                distro.to_string(),
                "--".to_string(),
                "sh".to_string(),
                "-c".to_string(),
                WSL_SYSTEMD_PROBE_SCRIPT.to_string(),
            ];
            let output = cc_cli_adapters::run_with_timeout(
                wsl_path,
                &args,
                std::time::Duration::from_secs(3),
            );
            let scope = parse_systemd_scope_probe(output.as_deref());
            info!(distro = %distro, scope = ?scope, "wsl systemd --user probe");
            scope
        })
}

/// 会话 argv 前缀与策略结果（W6）。`outcome = None` = 配额开关关着，不覆盖 Job 的结果。
pub(super) struct WslScopePlan {
    pub(super) prefix: Vec<String>,
    pub(super) outcome: Option<crate::models::PolicyOutcome>,
    /// Applied 时实际下发的配额（`CPUWeight=20, MemoryHigh=25%` / `CPUWeight=20`），
    /// 进 `ResourcePolicyStatus.reason` 让用户看得到"限了什么"。非 Applied 为 None。
    pub(super) applied_summary: Option<String>,
}

/// 三态：关 → 无前缀；开且可用 → `systemd-run --user --scope`；开但不可用 → `nice -n 10` + Degraded。
///
/// `memory_high_percent == 0` = 不设 `MemoryHigh`（默认，与 0.12.21 一致）；>0 钳到 1..=90。
///
/// **只前缀 argv，不重新引用脚本**：脚本路径 / `-lic` 字符串原样跟在 `--` 之后。
pub(super) fn plan_wsl_scope(
    enabled: bool,
    scope: Option<&WslSystemdScope>,
    session_id: &str,
    cpu_weight: u32,
    memory_high_percent: u32,
) -> WslScopePlan {
    if !enabled {
        return WslScopePlan {
            prefix: Vec::new(),
            outcome: None,
            applied_summary: None,
        };
    }
    let scope = scope.cloned().unwrap_or(WslSystemdScope::NoSystemd);
    if scope.is_available() {
        let unit = crate::services::wsl_cgroup_stats::wsl_scope_unit_name(session_id);
        let weight = cpu_weight.clamp(1, 10_000);
        let mut prefix = vec![
            "systemd-run".to_string(),
            "--user".to_string(),
            "--scope".to_string(),
            "-q".to_string(),
            format!("--unit={unit}"),
            "-p".to_string(),
            format!("CPUWeight={weight}"),
        ];
        let mut summary = format!("CPUWeight={weight}");
        if memory_high_percent > 0 {
            let memory_high = memory_high_percent
                .min(crate::models::performance_settings::MAX_WSL_MEMORY_HIGH_PERCENT);
            prefix.push("-p".to_string());
            prefix.push(format!("MemoryHigh={memory_high}%"));
            summary.push_str(&format!(", MemoryHigh={memory_high}%"));
        }
        prefix.push("--".to_string());
        return WslScopePlan {
            prefix,
            outcome: Some(crate::models::PolicyOutcome::Applied),
            applied_summary: Some(summary),
        };
    }
    WslScopePlan {
        prefix: vec!["nice".to_string(), "-n".to_string(), "10".to_string()],
        outcome: Some(crate::models::PolicyOutcome::degraded(
            scope.degraded_reason(),
        )),
        applied_summary: None,
    }
}

pub(super) const WSL_BASH_EVAL_FLAG: &str = "-lic";
#[cfg(windows)]
pub(super) const WSL_BASH_LOGIN_FLAG: &str = "-l";
pub(super) const WSL_PROXY_ENV_KEYS: [&str; 8] = [
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "ALL_PROXY",
    "NO_PROXY",
    "http_proxy",
    "https_proxy",
    "all_proxy",
    "no_proxy",
];

#[derive(Debug, Clone)]
pub(super) struct ResolvedWslLaunch {
    pub(super) wsl_path: PathBuf,
    pub(super) distro: String,
    pub(super) remote_path: String,
    pub(super) workspace_remote_path: Option<String>,
    pub(super) launch_cwd: Option<String>,
    pub(super) windows_host: Option<String>,
    /// W6：`-- ` 之后、`bash` 之前的 argv 前缀（`systemd-run … --` / `nice -n 10` / 空）。
    pub(super) scope_prefix: Vec<String>,
    /// W6：配额策略结果，spawn 后覆盖 `resource_policy` 状态；`None` = 开关关着。
    pub(super) scope_outcome: Option<crate::models::PolicyOutcome>,
    /// W6：Applied 时实际下发的配额摘要，进 `ResourcePolicyStatus.reason`。
    pub(super) scope_summary: Option<String>,
}

impl ResolvedWslLaunch {
    fn cli_cwd(&self) -> &str {
        self.launch_cwd
            .as_deref()
            .or(self.workspace_remote_path.as_deref())
            .unwrap_or(&self.remote_path)
    }

    pub(super) fn project_cwd(&self) -> &str {
        self.launch_cwd.as_deref().unwrap_or(&self.remote_path)
    }

    /// The hook synchronizer writes through the Windows filesystem, while cwd
    /// is a Linux path. Use this distro's share, including native /home paths.
    pub(super) fn launch_cwd_host_path(&self) -> Option<String> {
        self.launch_cwd
            .as_ref()
            .map(|cwd| format!(r"\\wsl.localhost\{}{}", self.distro, cwd.replace('/', r"\")))
    }
}

#[cfg(windows)]
fn resolve_wsl_launch_cwd(path: &str, distro: &str) -> Result<String> {
    if path.trim().is_empty() || path.chars().any(char::is_control) {
        return Err(anyhow!(
            "WSL launch cwd must be a non-empty absolute directory"
        ));
    }
    let path = path.trim();
    let normalized = path.replace('\\', "/");
    let unc = normalized
        .strip_prefix("//wsl.localhost/")
        .or_else(|| normalized.strip_prefix("//wsl$/"));
    if let Some(unc) = unc {
        let (path_distro, guest) = unc.split_once('/').unwrap_or((unc, ""));
        if !path_distro.eq_ignore_ascii_case(distro) {
            return Err(anyhow!("WSL cwd belongs to a different distro"));
        }
        return Ok(format!("/{guest}"));
    }
    if path.starts_with('/') && !path.starts_with("//") {
        return Ok(path.to_string());
    }
    let drive = normalized.strip_prefix("//?/").unwrap_or(&normalized);
    if drive.as_bytes().get(2) == Some(&b'/') {
        if let Some(path) = windows_path_to_wsl(Path::new(drive)) {
            return Ok(path);
        }
    }
    Err(anyhow!(
        "WSL cwd must be an absolute Linux, Windows drive, or matching WSL UNC path"
    ))
}

#[cfg(windows)]
fn validate_wsl_launch_cwd(wsl: &ResolvedWslLaunch, cwd: &str) -> Result<()> {
    use std::process::Stdio;
    use std::time::{Duration, Instant};
    // Raw arguments, no shell evaluation: quotes/metacharacters in paths stay data.
    let mut child = cc_cli_adapters::no_window_command(&wsl.wsl_path.to_string_lossy())
        .args(["-d", &wsl.distro, "--exec", "test", "-d", cwd])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(_)) => {
                return Err(anyhow!(
                    "WSL launch cwd does not exist or is not a directory: {}",
                    cwd
                ))
            }
            Ok(None) if started.elapsed() < Duration::from_secs(10) => {
                std::thread::sleep(Duration::from_millis(25));
            }
            result => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(anyhow!(
                    "WSL launch cwd validation failed or timed out: {:?}",
                    result
                ));
            }
        }
    }
}

/// Cleanup ownership for the WSL-side configuration directory created by a
/// managed Pi-family launch. The key is derived from the CC-Panes session id
/// before this descriptor is constructed, so cleanup never receives a user
/// path; `managed_base` is one of the adapter-owned directory-name constants.
#[derive(Debug, Clone)]
pub(super) struct WslManagedPiStateCleanup {
    wsl_path: PathBuf,
    distro: String,
    state_key: String,
    managed_base: &'static str,
}

impl WslManagedPiStateCleanup {
    pub(super) fn new(
        wsl: &ResolvedWslLaunch,
        session_id: &str,
        managed_base: &'static str,
    ) -> Self {
        Self {
            wsl_path: wsl.wsl_path.clone(),
            distro: wsl.distro.clone(),
            state_key: cc_cli_adapters::pi_managed_state_key(session_id),
            managed_base,
        }
    }

    /// Queue the WSL cleanup outside the terminal lifecycle lock. A wedged WSL
    /// service must not hold up a user close or application shutdown.
    #[cfg(windows)]
    pub(super) fn cleanup(&self) {
        let cleanup = self.clone();
        if let Err(error) = std::thread::Builder::new()
            .name("pi-wsl-cleanup".to_string())
            .spawn(move || cleanup.cleanup_blocking())
        {
            warn!(
                distro = %self.distro,
                error = %error,
                "failed to schedule WSL managed Pi state cleanup"
            );
        }
    }

    #[cfg(not(windows))]
    pub(super) fn cleanup(&self) {}

    #[cfg(windows)]
    fn cleanup_blocking(&self) {
        let succeeded = self.cleanup_with(|wsl_path, distro, script| {
            cc_cli_adapters::run_wsl_script_via_stdin(wsl_path, distro, script, &[]).is_some()
        });
        if !succeeded {
            warn!(
                distro = %self.distro,
                state_key = %self.state_key,
                "best-effort WSL managed Pi state cleanup did not complete"
            );
        }
    }

    #[cfg(windows)]
    fn cleanup_with<F>(&self, run: F) -> bool
    where
        F: FnOnce(&Path, &str, &str) -> bool,
    {
        let Some(script) = build_wsl_managed_pi_cleanup_script(&self.state_key, self.managed_base)
        else {
            return false;
        };
        run(&self.wsl_path, &self.distro, &script)
    }
}

/// State keys are generated by `pi_managed_state_key`. Keep the cleanup path
/// constrained even if a descriptor is ever reconstructed from persisted data.
#[cfg(windows)]
fn is_safe_wsl_managed_pi_state_key(state_key: &str) -> bool {
    state_key.starts_with("session-")
        && state_key.len() <= 160
        && state_key
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
}

/// Build the destructive portion as a stdin-fed bash script. The parent
/// directories and leaf are all rejected when symlinks, so this cannot turn a
/// safe session key into a recursive deletion of an unrelated user directory.
#[cfg(windows)]
fn build_wsl_managed_pi_cleanup_script(state_key: &str, managed_base: &str) -> Option<String> {
    if !is_safe_wsl_managed_pi_state_key(state_key) {
        return None;
    }
    Some(format!(
        r#"CCPANES_WSL_PI_MANAGED_BASE="$HOME/.cc-panes/{managed_base}/runs"
CCPANES_WSL_PI_MANAGED_ROOT="$CCPANES_WSL_PI_MANAGED_BASE/{state_key}"
if [ -L "$HOME/.cc-panes" ] || [ -L "$HOME/.cc-panes/{managed_base}" ] || [ -L "$CCPANES_WSL_PI_MANAGED_BASE" ]; then
  exit 0
fi
if [ -d "$CCPANES_WSL_PI_MANAGED_ROOT" ] && [ ! -L "$CCPANES_WSL_PI_MANAGED_ROOT" ]; then
  rm -rf -- "$CCPANES_WSL_PI_MANAGED_ROOT"
fi
"#
    ))
}

fn is_wsl_proxy_env_key(key: &str) -> bool {
    WSL_PROXY_ENV_KEYS
        .iter()
        .any(|candidate| key.eq_ignore_ascii_case(candidate))
}

pub(super) fn strip_wsl_proxy_env_vars(env_vars: &mut HashMap<String, String>) {
    env_vars.retain(|key, _| !is_wsl_proxy_env_key(key));
}

/// WSL 内注册 ccpanes MCP 的前置命令（`grok mcp add`）。
///
/// 用 CLI 自己的子命令而不是宿主侧写 `~/.grok/config.toml`：后者要 wslpath + UNC
/// 跨系统写文件，而 `grok mcp add -t http -s user` 让 grok 自己写自己的配置。
///
/// **`--` 分隔符是必须的**：`grok mcp add` 的 `[ARGS]...` 会吞掉后续 flag
/// （`--help` 明写「Place them after `--`」），不加会让 URL 后的内容落进 server 参数。
///
/// URL 过 `shell_escape`，**整条命令不含任何 `$(...)` 命令替换**——经 wsl.exe argv
/// 传递的脚本一旦含 `"$(cmd arg)"` 会被静默搅坏（见 CLAUDE.md 的 argv 引号坑）。
///
/// 返回的命令引用 `$CCPANES_CLI_BIN`，**必须在 native CLI 解析前置块之后**下发，
/// 否则变量还没赋值、展开成空字符串。
///
/// 注册失败不阻断启动（`|| true`）：降级为无 MCP 的会话，比启动直接失败要好。
pub(super) fn wsl_grok_mcp_register_command(
    windows_host: Option<&str>,
    env_vars: &HashMap<String, String>,
) -> Option<String> {
    let port = env_vars.get("CC_PANES_API_PORT")?;
    let token = env_vars.get("CC_PANES_API_TOKEN")?;
    let url = build_wsl_mcp_url(windows_host?, port, token);

    Some(format!(
        "\"$CCPANES_CLI_BIN\" mcp add ccpanes -t http -s user -- {} >/dev/null 2>&1 || true",
        super::TerminalService::shell_escape(&url)
    ))
}

pub(super) fn build_wsl_mcp_url(windows_host: &str, port: &str, token: &str) -> String {
    format!("http://{}:{}/mcp?token={}", windows_host, port, token)
}

/// 环境变量名：Codex 经 `bearer_token_env_var` 读 ccpanes MCP 的 Bearer token。
/// 与 terminal_service 的 WSLENV 透传键一致；改名两边同步。
pub(crate) const CODEX_MCP_BEARER_ENV: &str = "CC_PANES_API_TOKEN";

/// 给 WSL 内 Codex 下发 ccpanes MCP 的 `-c` 覆盖：URL **不含 token**（只带 launchId），
/// 认证走 `bearer_token_env_var` → orchestrator 的 Bearer 校验。argv 对同机其他用户
/// / 进程列表可见，token 必须不在里面；Claude 那条路径仍是落盘 MCP 配置文件，不在此列。
pub(super) fn push_codex_ccpanes_mcp_overrides(
    codex_args: &mut Vec<String>,
    windows_host: &str,
    port: &str,
    launch_id: Option<&str>,
) {
    let mut mcp_url = format!("http://{}:{}/mcp", windows_host, port);
    if let Some(launch_id) = launch_id.filter(|value| !value.is_empty()) {
        mcp_url.push_str("?launchId=");
        mcp_url.push_str(launch_id);
    }
    codex_args.push("-c".to_string());
    codex_args.push(format!(
        "mcp_servers.ccpanes.url={}",
        format_toml_value_for_cli(&toml::Value::String(mcp_url))
    ));
    codex_args.push("-c".to_string());
    codex_args.push(format!(
        "mcp_servers.ccpanes.bearer_token_env_var={}",
        format_toml_value_for_cli(&toml::Value::String(CODEX_MCP_BEARER_ENV.to_string()))
    ));
    codex_args.push("-c".to_string());
    codex_args.push("mcp_servers.ccpanes.enabled=true".to_string());
    codex_args.push("-c".to_string());
    codex_args.push(cc_cli_adapters::ccpanes_enabled_tools_override());
}

/// WSL 内跑的探活脚本：收集候选宿主地址，逐个对 orchestrator `/api/health` 发最小 HTTP
/// 请求，命中本 orchestrator 独有的 `{"status":"ok"}` 就 echo 该 host 并退出。
/// `$1` = 端口。全程带 `timeout 1` 逐候选兜底，缺 bash/timeout 则整体失败（调用方回退）。
fn wsl_host_probe_script() -> &'static str {
    r#"port="$1"
gw=$(ip route show default 2>/dev/null | awk '/default/ {print $3; exit}')
ns=$(awk '/^nameserver/ {print $2}' /etc/resolv.conf 2>/dev/null)
for h in 127.0.0.1 $gw $ns; do
  [ -n "$h" ] || continue
  resp=$(timeout 1 bash -c "exec 3<>/dev/tcp/$h/$port && printf 'GET /api/health HTTP/1.0\r\nConnection: close\r\n\r\n' >&3 && head -c 256 <&3" 2>/dev/null)
  case "$resp" in *'"status"'*) printf '%s' "$h"; exit 0;; esac
done
exit 1
"#
}

/// 把探活脚本 base64 编码后包进一条 `bash -c` 参数，彻底避开 wsl.exe→bash 的引号地狱。
/// 结果形如 `echo <base64> | base64 -d | bash -s <port>`，只含字母数字/`+//=`/管道/空格。
#[cfg(windows)]
fn wsl_host_probe_bash_arg(port: u16) -> String {
    use base64::Engine as _;
    let encoded = base64::engine::general_purpose::STANDARD.encode(wsl_host_probe_script());
    format!("echo {encoded} | base64 -d | bash -s {port}")
}

#[cfg(windows)]
fn probe_reachable_wsl_windows_host(
    wsl_path: &std::path::Path,
    distro: &str,
    port: u16,
) -> Option<String> {
    let arg = wsl_host_probe_bash_arg(port);
    let output = crate::utils::no_window_command(wsl_path)
        .args(["-d", distro, "bash", "-c", &arg])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let host = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if host.is_empty() {
        None
    } else {
        Some(host)
    }
}

#[cfg(windows)]
fn rewrite_local_mcp_url_for_wsl(url: &str, windows_host: &str) -> String {
    for prefix in ["http://127.0.0.1:", "http://localhost:", "http://[::1]:"] {
        if let Some(rest) = url.strip_prefix(prefix) {
            return format!("http://{}:{}", windows_host, rest);
        }
    }
    url.to_string()
}

fn shell_escape_posix(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

fn sanitize_wsl_script_component(value: &str) -> String {
    let sanitized = value
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric() || *ch == '-' || *ch == '_')
        .collect::<String>();
    if sanitized.is_empty() {
        "session".to_string()
    } else {
        sanitized
    }
}

fn render_wsl_launch_script(commands: &[String]) -> String {
    let mut script = String::from(
        "#!/usr/bin/env bash\nset -e\numask 077\nchmod 600 \"$0\" 2>/dev/null || true\ncase \"${LC_ALL:-${LANG:-}}\" in *[Uu][Tt][Ff]-8|*[Uu][Tt][Ff]8) ;; *) export LC_ALL=C.UTF-8 LANG=C.UTF-8 ;; esac\n",
    );
    for command in commands {
        script.push_str(command);
        script.push('\n');
    }
    script
}

#[cfg(windows)]
fn probe_wsl_locale_summary(wsl_path: &Path, distro: &str) -> Option<String> {
    let args = vec![
        "-d".to_string(),
        distro.to_string(),
        "--".to_string(),
        "locale".to_string(),
    ];
    let output =
        cc_cli_adapters::run_with_timeout(wsl_path, &args, std::time::Duration::from_secs(2))?;
    let mut summary = output
        .lines()
        .filter(|line| line.starts_with("LANG=") || line.starts_with("LC_ALL="))
        .collect::<Vec<_>>()
        .join(" ");
    if summary.is_empty() {
        summary = output.lines().next().unwrap_or_default().to_string();
    }
    if summary.chars().count() > 200 {
        summary = summary.chars().take(200).collect();
    }
    (!summary.is_empty()).then_some(summary)
}

#[cfg(windows)]
fn push_wsl_env_exports(remote_parts: &mut Vec<String>, env_vars: &HashMap<String, String>) {
    let mut keys = env_vars.keys().collect::<Vec<_>>();
    keys.sort();
    for key in keys {
        if TerminalService::is_valid_env_key(key) {
            if let Some(value) = env_vars.get(key) {
                remote_parts.push(format!(
                    "export {}={}",
                    key,
                    TerminalService::shell_escape(value)
                ));
            }
        } else {
            warn!("Skipping WSL env var with invalid key: {}", key);
        }
    }
}

#[cfg(windows)]
fn push_wsl_provider_env_unsets(remote_parts: &mut Vec<String>, cli_tool: CliTool, managed: bool) {
    push_wsl_provider_env_unsets_except(remote_parts, cli_tool, managed, &[]);
}

/// Remove inherited managed-provider settings while preserving values that were
/// forwarded directly through WSLENV for the current launch.
#[cfg(windows)]
fn push_wsl_provider_env_unsets_except(
    remote_parts: &mut Vec<String>,
    cli_tool: CliTool,
    managed: bool,
    preserved_keys: &[String],
) {
    if !managed {
        return;
    }
    for key in crate::services::managed_provider_conflict_env_keys(cli_tool) {
        if !preserved_keys.iter().any(|preserved| preserved == key) {
            remote_parts.push(format!("unset {key}"));
        }
    }
}

#[cfg(windows)]
fn remove_wsl_env_forwarding(env_vars: &mut HashMap<String, String>, keys: &[&str]) {
    let Some(existing) = env_vars.get("WSLENV") else {
        return;
    };
    let entries = existing
        .split(':')
        .filter(|entry| {
            !entry.is_empty() && !keys.iter().any(|key| entry.split('/').next() == Some(*key))
        })
        .map(str::to_string)
        .collect::<Vec<_>>();
    if entries.is_empty() {
        env_vars.remove("WSLENV");
    } else {
        env_vars.insert("WSLENV".to_string(), entries.join(":"));
    }
}

/// Add controlled Windows-to-WSL environment forwarding entries. Replacing an
/// existing entry for the same key prevents launch-provided WSLENV modifiers
/// from changing the credential value during conversion.
#[cfg(windows)]
pub(super) fn forward_wsl_env_vars(env_vars: &mut HashMap<String, String>, keys: &[String]) {
    if keys.is_empty() {
        return;
    }

    let mut entries = env_vars
        .get("WSLENV")
        .map(|value| {
            value
                .split(':')
                .filter(|entry| !entry.is_empty())
                .map(str::to_string)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();

    for key in keys {
        if !TerminalService::is_valid_env_key(key) {
            warn!("Skipping invalid WSLENV key: {}", key);
            continue;
        }
        entries.retain(|entry| entry.split('/').next() != Some(key.as_str()));
        entries.push(format!("{key}/u"));
    }

    env_vars.insert("WSLENV".to_string(), entries.join(":"));
}

/// The Pi family expands `~` in its own environment variables but the shell
/// prelude must expand it before copying CC-Panes Skills into the isolated
/// config root.
#[cfg(windows)]
fn configure_managed_pi_wsl_state(
    env_vars: &mut HashMap<String, String>,
    session_id: &str,
    managed_base: &'static str,
    agent_home_dir: &'static str,
) {
    let state_key = cc_cli_adapters::pi_managed_state_key(session_id);
    env_vars.insert(
        cc_cli_adapters::PI_CODING_AGENT_DIR_ENV.to_string(),
        format!("~/.cc-panes/{managed_base}/runs/{state_key}"),
    );
    env_vars.insert(
        cc_cli_adapters::PI_CODING_AGENT_SESSION_DIR_ENV.to_string(),
        format!("~/{agent_home_dir}/agent/sessions/ccpanes-managed"),
    );
}

/// A managed WSL Pi-family launch owns this exact directory. The final path
/// component is generated by the adapter from the CC-Panes session id, so the
/// EXIT trap never receives a user-controlled recursive deletion target.
#[cfg(windows)]
fn build_wsl_managed_pi_cleanup_prelude(
    session_id: &str,
    managed_base: &'static str,
) -> Vec<String> {
    let state_key = cc_cli_adapters::pi_managed_state_key(session_id);
    vec![
        format!("CCPANES_WSL_PI_MANAGED_BASE=\"$HOME/.cc-panes/{managed_base}/runs\""),
        format!(
            "CCPANES_WSL_PI_MANAGED_ROOT=\"$CCPANES_WSL_PI_MANAGED_BASE/{state_key}\""
        ),
        format!(
            "trap 'CCPANES_WSL_PI_EXIT=$?; if [ ! -L \"$HOME/.cc-panes\" ] && [ ! -L \"$HOME/.cc-panes/{managed_base}\" ] && [ ! -L \"$CCPANES_WSL_PI_MANAGED_BASE\" ] && [ -d \"$CCPANES_WSL_PI_MANAGED_ROOT\" ] && [ ! -L \"$CCPANES_WSL_PI_MANAGED_ROOT\" ]; then rm -rf -- \"$CCPANES_WSL_PI_MANAGED_ROOT\" || true; fi; exit \"$CCPANES_WSL_PI_EXIT\"' EXIT"
        ),
    ]
}

#[cfg(windows)]
fn push_wsl_ccpanes_env_exports(
    remote_parts: &mut Vec<String>,
    env_vars: &HashMap<String, String>,
) {
    let mut keys = env_vars
        .keys()
        .filter(|key| key.starts_with("CC_PANES_"))
        .collect::<Vec<_>>();
    keys.sort();
    for key in keys {
        if TerminalService::is_valid_env_key(key) {
            if let Some(value) = env_vars.get(key) {
                remote_parts.push(format!(
                    "export {}={}",
                    key,
                    TerminalService::shell_escape(value)
                ));
            }
        }
    }
}

/// Windows 进程环境到不了 guest bash。把 FORCE_COLOR / TERM 等写进远程脚本，
/// 否则 WSL 里的 Claude 仍按 hasColors()=false 画灰屏。
#[cfg(windows)]
fn push_wsl_cli_color_env_exports(
    remote_parts: &mut Vec<String>,
    env_vars: &HashMap<String, String>,
) {
    remote_parts.push("unset NO_COLOR".to_string());
    remote_parts.push("unset NODE_DISABLE_COLORS".to_string());
    for key in crate::utils::CLI_COLOR_ENV_FORWARD_KEYS {
        if let Some(value) = env_vars.get(*key) {
            if TerminalService::is_valid_env_key(key) {
                remote_parts.push(format!(
                    "export {}={}",
                    key,
                    TerminalService::shell_escape(value)
                ));
            }
        }
    }
}

/// 并行度键（docs/107 P2）：WSLENV 已把宿主值透传进 guest，这里再按
/// `export K=${K:-v}` 兜一层——WSLENV 没带到、或登录 profile 清掉时补上，但
/// profile 自己设的值优先。只有五个非路径键；`RIPGREP_CONFIG_PATH` 是宿主路径，
/// 只走 WSLENV `/p` 翻译，不在脚本里写死。
#[cfg(windows)]
fn push_wsl_perf_env_exports(remote_parts: &mut Vec<String>, env_vars: &HashMap<String, String>) {
    remote_parts.extend(crate::utils::perf_env::remote_export_statements(
        env_vars,
        TerminalService::shell_escape,
    ));
}

#[cfg(windows)]
fn collect_wsl_codex_source_dirs(source_root: &Path) -> Result<Vec<String>> {
    let version_path = source_root.join(VERSION_FILE_NAME);
    if !version_path.is_file() {
        return Err(anyhow!(
            "Bundled Codex skill source is missing version stamp: {}",
            version_path.display()
        ));
    }

    let prefix = format!("{}-", BUNDLED_NAMESPACE);
    let mut dirs = Vec::new();
    for entry in std::fs::read_dir(source_root)? {
        let entry = entry?;
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }

        let Some(dir_name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        if !dir_name.starts_with(&prefix) || !path.join("SKILL.md").is_file() {
            continue;
        }
        dirs.push(dir_name.to_string());
    }

    dirs.sort();
    if dirs.is_empty() {
        return Err(anyhow!(
            "Bundled Codex skill source is empty: {}",
            source_root.display()
        ));
    }

    Ok(dirs)
}

#[cfg(windows)]
fn collect_wsl_pi_source_dirs(source_root: &Path) -> Result<Vec<String>> {
    let version_path = source_root.join(VERSION_FILE_NAME);
    if !version_path.is_file() {
        return Err(anyhow!(
            "Bundled Pi skill source is missing version stamp: {}",
            version_path.display()
        ));
    }

    let prefix = format!("{}-", BUNDLED_NAMESPACE);
    let mut dirs = Vec::new();
    for entry in std::fs::read_dir(source_root)? {
        let entry = entry?;
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }

        let Some(dir_name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        if !dir_name.starts_with(&prefix) || !path.join("SKILL.md").is_file() {
            continue;
        }
        dirs.push(dir_name.to_string());
    }

    dirs.sort();
    if dirs.is_empty() {
        return Err(anyhow!(
            "Bundled Pi skill source is empty: {}",
            source_root.display()
        ));
    }

    Ok(dirs)
}

/// WSL 内 `~/.codex/skills` 下记录「上次由 CC-Panes 放进来的内置 skill 目录名」的清单文件。
#[cfg(any(windows, test))]
const WSL_MANAGED_LIST_FILE_NAME: &str = ".ccpanes-managed-skills";

/// Codex 内置 skill 在 WSL 里的投递：**符号链接**到宿主 managed 目录的 `/mnt/...` 路径，
/// 不再拷贝（docs/110 批 4）。
///
/// 为什么不用本机那条 `-c skills.config=[{path=...}]`：codex 0.169.0 实测它不会把
/// `~/.codex/skills` / `.agents/skills` 之外的目录加进技能清单（`codex debug prompt-input`
/// 里看不到，docs/110 §7 #1），在 WSL 里换成它等于把技能全丢了。符号链接 Codex 会跟随
/// （同一实测），内容始终是宿主那份，不再有过期拷贝；链接本身是 guest 里唯一的残留。
///
/// - 只碰我们的东西：清单里有、本次期望集里没有的 `ccpanes-*` 删掉（门控 skill 关掉后要消失）；
///   期望项是符号链接、不存在、或是清单里记着的旧拷贝时才（重）建链接；用户自建的同名真实
///   目录（不在清单里）原样保留。`rm -rf` 作用在符号链接上只删链接本身。
/// - 旧版拷贝留下的版本戳文件一并删掉。
#[cfg(any(windows, test))]
fn build_wsl_codex_skill_link_prelude(source_wsl_path: &str, dir_names: &[String]) -> Vec<String> {
    let expected_list = dir_names.join(" ");
    let mut commands = vec![
        format!(
            "CCPANES_WSL_CODEX_SRC={}",
            shell_escape_posix(source_wsl_path)
        ),
        "CCPANES_WSL_CODEX_DST=\"${CODEX_HOME:-$HOME/.codex}/skills\"".to_string(),
        format!(
            "CCPANES_WSL_CODEX_MANAGED_LIST=\"$CCPANES_WSL_CODEX_DST/{WSL_MANAGED_LIST_FILE_NAME}\""
        ),
        format!(
            "CCPANES_WSL_CODEX_EXPECTED={}",
            shell_escape_posix(&expected_list)
        ),
        "CCPANES_WSL_CODEX_PREVIOUS=\"$(cat \"$CCPANES_WSL_CODEX_MANAGED_LIST\" 2>/dev/null || true)\""
            .to_string(),
        "mkdir -p \"$CCPANES_WSL_CODEX_DST\"".to_string(),
        "for ccpanes_dir in $CCPANES_WSL_CODEX_PREVIOUS; do case \" $CCPANES_WSL_CODEX_EXPECTED \" in *\" $ccpanes_dir \"*) ;; *) case \"$ccpanes_dir\" in ccpanes-*) rm -rf -- \"$CCPANES_WSL_CODEX_DST/$ccpanes_dir\" ;; esac ;; esac; done"
            .to_string(),
    ];
    for dir_name in dir_names {
        let name = shell_escape_posix(dir_name);
        commands.push(format!(
            "CCPANES_WSL_CODEX_LINK=\"$CCPANES_WSL_CODEX_DST\"/{name}; case \" $CCPANES_WSL_CODEX_PREVIOUS \" in *\" \"{name}\" \"*) CCPANES_WSL_CODEX_OURS=1 ;; *) CCPANES_WSL_CODEX_OURS=0 ;; esac; if [ -L \"$CCPANES_WSL_CODEX_LINK\" ] || [ ! -e \"$CCPANES_WSL_CODEX_LINK\" ] || [ \"$CCPANES_WSL_CODEX_OURS\" = 1 ]; then rm -rf -- \"$CCPANES_WSL_CODEX_LINK\"; ln -s \"$CCPANES_WSL_CODEX_SRC\"/{name} \"$CCPANES_WSL_CODEX_LINK\"; fi"
        ));
    }
    commands.push(format!(
        "rm -f -- \"$CCPANES_WSL_CODEX_DST\"/{}",
        shell_escape_posix(VERSION_FILE_NAME)
    ));
    commands.push(
        "printf '%s' \"$CCPANES_WSL_CODEX_EXPECTED\" > \"$CCPANES_WSL_CODEX_MANAGED_LIST\""
            .to_string(),
    );
    commands
}

#[cfg(windows)]
fn build_wsl_pi_skill_sync_prelude(
    source_wsl_path: &str,
    dir_names: &[String],
    agent_home_dir: &'static str,
) -> Vec<String> {
    let mut commands = vec![
        format!(
            "CCPANES_WSL_PI_SRC={}",
            shell_escape_posix(source_wsl_path)
        ),
        format!(
            "CCPANES_WSL_PI_ROOT=\"${{PI_CODING_AGENT_DIR:-$HOME/{agent_home_dir}/agent}}\""
        ),
        "case \"$CCPANES_WSL_PI_ROOT\" in '~') CCPANES_WSL_PI_ROOT=\"$HOME\" ;; '~/'*) CCPANES_WSL_PI_ROOT=\"$HOME/${CCPANES_WSL_PI_ROOT#~/}\" ;; esac".to_string(),
        "CCPANES_WSL_PI_DST=\"$CCPANES_WSL_PI_ROOT/skills\"".to_string(),
        format!(
            "CCPANES_WSL_DEFAULT_SKILLS_VERSION_FILE={}",
            shell_escape_posix(VERSION_FILE_NAME)
        ),
        "CCPANES_WSL_NEEDS_SYNC=0".to_string(),
        "if [ ! -f \"$CCPANES_WSL_PI_DST/$CCPANES_WSL_DEFAULT_SKILLS_VERSION_FILE\" ]; then CCPANES_WSL_NEEDS_SYNC=1; fi".to_string(),
        "if [ \"$CCPANES_WSL_NEEDS_SYNC\" -eq 0 ] && [ \"$(cat \"$CCPANES_WSL_PI_SRC/$CCPANES_WSL_DEFAULT_SKILLS_VERSION_FILE\")\" != \"$(cat \"$CCPANES_WSL_PI_DST/$CCPANES_WSL_DEFAULT_SKILLS_VERSION_FILE\")\" ]; then CCPANES_WSL_NEEDS_SYNC=1; fi".to_string(),
    ];

    for dir_name in dir_names {
        commands.push(format!(
            "if [ \"$CCPANES_WSL_NEEDS_SYNC\" -eq 0 ] && [ ! -f \"$CCPANES_WSL_PI_DST/{}/SKILL.md\" ]; then CCPANES_WSL_NEEDS_SYNC=1; fi",
            dir_name
        ));
    }

    commands.push(
        "if [ \"$CCPANES_WSL_NEEDS_SYNC\" -eq 1 ]; then mkdir -p \"$CCPANES_WSL_PI_DST\"; fi"
            .to_string(),
    );
    // Pi 的真实用户目录不能按前缀递归清空：用户可能有自建 ccpanes-* Skills。
    // 只覆盖本次发布清单里的 SKILL.md，剩余目录保留给用户和旧版本回滚。
    for dir_name in dir_names {
        commands.push(format!(
            "if [ \"$CCPANES_WSL_NEEDS_SYNC\" -eq 1 ]; then mkdir -p \"$CCPANES_WSL_PI_DST/{}\"; fi",
            dir_name
        ));
        commands.push(format!(
            "if [ \"$CCPANES_WSL_NEEDS_SYNC\" -eq 1 ]; then cp \"$CCPANES_WSL_PI_SRC/{}/SKILL.md\" \"$CCPANES_WSL_PI_DST/{}/SKILL.md\"; fi",
            dir_name, dir_name
        ));
    }
    commands.push("if [ \"$CCPANES_WSL_NEEDS_SYNC\" -eq 1 ]; then cp \"$CCPANES_WSL_PI_SRC/$CCPANES_WSL_DEFAULT_SKILLS_VERSION_FILE\" \"$CCPANES_WSL_PI_DST/$CCPANES_WSL_DEFAULT_SKILLS_VERSION_FILE\"; fi".to_string());

    commands
}

/// 同一份 Claude MCP 配置的**两种形式**，一次算清避免两侧各拼各的：
/// - `.1` 宿主侧写文件用的 Windows 路径（`C:\Users\...\.cc-panes\wsl-claude-mcp-<id>.json`）
/// - `.2` 传给 WSL 内 CLI `--mcp-config` 的路径（`/mnt/c/Users/.../wsl-claude-mcp-<id>.json`）
///
/// 这两个**不是同一个字符串**：把 Windows 形式交给 WSL 内进程会当成相对路径，
/// 把 `/mnt/...` 形式交给 Windows 进程会被解析成 `D:\mnt\c\...`（盘符相对）。
/// `.0` 是文件名，供同目录的残留清扫比对。
#[cfg(windows)]
fn wsl_claude_mcp_config_paths(
    data_dir: &Path,
    session_id: &str,
) -> Result<(String, std::path::PathBuf, String)> {
    let file_name = format!(
        "wsl-claude-mcp-{}.json",
        sanitize_wsl_claude_session_id(session_id)
    );
    let windows_path = data_dir.join(&file_name);
    let wsl_path = windows_path_to_wsl(&windows_path).ok_or_else(|| {
        anyhow!(
            "Failed to translate Claude MCP config path to WSL path: {}",
            windows_path.display()
        )
    })?;
    Ok((file_name, windows_path, wsl_path))
}

fn sanitize_wsl_claude_session_id(session_id: &str) -> String {
    session_id
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric() || *ch == '-')
        .collect()
}

/// PTY exit retires Claude MCP configs for delayed collection: Claude jobs may
/// still reference them. Other launch-only artifacts keep their existing cleanup.
pub(super) fn cleanup_session_mcp_configs(data_dir: &std::path::Path, session_id: &str) {
    let sanitized = sanitize_wsl_claude_session_id(session_id);
    if sanitized.is_empty() || sanitized != session_id {
        return;
    }
    for file_name in [
        format!("mcp-{}.json", sanitized),
        format!("wsl-claude-mcp-{}.json", sanitized),
    ] {
        let path = data_dir.join(file_name);
        if path.exists() {
            if let Err(e) = cc_cli_adapters::mcp_config_lifecycle::retire_config(&path) {
                tracing::warn!(
                    session_id = %session_id,
                    path = %path.display(),
                    error = %e,
                    "Failed to retire per-session MCP config"
                );
            }
        }
    }

    // 每会话技能 staging（docs/110 批 1）：打退休标记，下次 staging 时按保留期回收。
    cc_cli_adapters::skill_mounts::retire_session_staging(data_dir, &sanitized);
    // 项目级 MCP 文件（docs/110 批 2）：同项目最后一个会话结束时按收据清掉我们的条目。
    cc_cli_adapters::project_mcp::release_session(data_dir, &sanitized);
    // 项目级技能链接（docs/110 §7 #1，本机 Codex）：只删没有其他会话租约要的、仍是我们的链接。
    cc_cli_adapters::project_skills::release_session(data_dir, &sanitized);

    let launch_dir = data_dir.join("wsl-launch");
    if let Ok(entries) = std::fs::read_dir(&launch_dir) {
        let suffix = format!("-{sanitized}.sh");
        for entry in entries.flatten() {
            let path = entry.path();
            if entry.file_name().to_string_lossy().ends_with(&suffix) && path.is_file() {
                let _ = std::fs::remove_file(path);
            }
        }
    }
    let kimi_config = data_dir
        .join("cli-adapters")
        .join("kimi")
        .join("configs")
        .join(format!("{sanitized}.json"));
    let _ = std::fs::remove_file(kimi_config);
    let opencode_session = data_dir
        .join("cli-adapters")
        .join("opencode")
        .join(&sanitized);
    let _ = std::fs::remove_dir_all(opencode_session);
}

pub(super) fn append_codex_resume_args(
    codex_args: &mut Vec<String>,
    resume_id: Option<&str>,
    initial_prompt: Option<&str>,
) {
    if let Some(resume_id) = resume_id {
        codex_args.push("resume".to_string());
        codex_args.push(resume_id.to_string());
    }

    if let Some(initial_prompt) = initial_prompt {
        codex_args.push(initial_prompt.to_string());
    }
}

fn push_codex_developer_instructions_arg(
    codex_args: &mut Vec<String>,
    append_system_prompt: Option<&str>,
) {
    let Some(prompt) = append_system_prompt
        .map(str::trim)
        .filter(|prompt| !prompt.is_empty())
    else {
        return;
    };

    codex_args.push("-c".to_string());
    codex_args.push(format!(
        "developer_instructions={}",
        format_toml_value_for_cli(&toml::Value::String(prompt.to_string()))
    ));
}

fn push_codex_yolo_mode_arg(codex_args: &mut Vec<String>) {
    codex_args.push("--dangerously-bypass-approvals-and-sandbox".to_string());
}

/// 生成 WSL Codex 的 MCP 禁用前导脚本（**不再隔离 CODEX_HOME**）。
///
/// 去隔离后 Codex 直接使用真实 `~/.codex`，`codex resume <id>` 能命中真实历史、
/// ccswitch 换 provider 后历史不丢。原先靠"复制+sanitize config 到隔离 home"实现的
/// 「关闭用户全局未列出的 MCP」改为 per-launch `-c mcp_servers.<name>.enabled=false`：
///
/// - 关哪些必须知道真实 config 里有哪些 server，而真实 config 在 WSL 内 —— 实测
///   `codex -c mcp_servers.X.enabled=false` 逐个禁用有效，整表 `mcp_servers={}` 无效，
///   故保留一小段最小 shell：grep 出 `[mcp_servers.NAME]` 顶层段名，对不在 allowed
///   集合里的 NAME 追加 `-c mcp_servers.NAME.enabled=false` 到 `$CCPANES_CODEX_MCP_DISABLE`，
///   在 codex 调用处展开。allowed 名单由 Rust 侧传入（已转义）。
/// - plugins 是 stable feature（默认开），用 `--disable plugins` 顶层 flag 关闭（见 build）；
///   marketplaces 非 config section、实测用户 config 无此段，无需处理。
fn push_wsl_codex_mcp_isolation_prelude(
    remote_parts: &mut Vec<String>,
    disable_unlisted_mcp_servers: bool,
    allowed_mcp_server_ids: &[String],
) {
    // 始终初始化，确保 codex 调用处展开 $CCPANES_CODEX_MCP_DISABLE 时变量已绑定。
    remote_parts.push("CCPANES_CODEX_MCP_DISABLE=\"\"".to_string());

    if !disable_unlisted_mcp_servers {
        return;
    }

    // allowed 集合：每行一个名字（含 ccpanes/shared 由调用方负责加入），供 grep -Fxq 精确匹配。
    let mut allowed = allowed_mcp_server_ids.to_vec();
    allowed.push("ccpanes".to_string());
    let allowed_lines = allowed.join("\n");

    // 枚举真实 ~/.codex/config.toml 的 [mcp_servers.NAME]（仅顶层段，排除 .env/.args 子表），
    // 对不在 allowed 里的 NAME 追加 -c 禁用。CCPANES_CODEX_REAL_HOME 尊重用户 CODEX_HOME。
    remote_parts.push("CCPANES_CODEX_REAL_HOME=\"${CODEX_HOME:-$HOME/.codex}\"".to_string());
    remote_parts.push(format!(
        "CCPANES_CODEX_ALLOWED={}",
        shell_escape_posix(&allowed_lines)
    ));
    remote_parts.push(
        r#"if [ -f "$CCPANES_CODEX_REAL_HOME/config.toml" ]; then
  for CCPANES_MCP_NAME in $(grep -oE '^\[mcp_servers\.[^].]+\]' "$CCPANES_CODEX_REAL_HOME/config.toml" | sed -E 's/^\[mcp_servers\.([^].]+)\]$/\1/' | sort -u); do
    if ! printf '%s\n' "$CCPANES_CODEX_ALLOWED" | grep -Fxq "$CCPANES_MCP_NAME"; then
      CCPANES_CODEX_MCP_DISABLE="$CCPANES_CODEX_MCP_DISABLE -c mcp_servers.$CCPANES_MCP_NAME.enabled=false"
    fi
  done
fi"#
        .to_string(),
    );
}

fn is_wsl_home_path(path: &str) -> bool {
    matches!(path.trim(), "~" | "~/")
}

/// 在 WSL 侧把 CLI 名解析成一个**原生 Linux** 可执行文件，解析结果写入 `$CCPANES_CLI_BIN`。
///
/// 为什么必须做这一步：WSL 默认开启 PATH interop，Windows 的整条 PATH 会追加到
/// WSL 的 PATH 上。发行版内没装某个 CLI 时，`claude` 会静默解析到 **Windows 那份**
/// （npm 生成的 shim，内容是 `exec ".../claude.exe" "$@"`）。它以 Windows 进程运行，
/// 于是把我们按 WSL 语境传进去的 POSIX 绝对路径按「当前盘符相对」解析：
/// cwd=/mnt/d/... 时 `--mcp-config /mnt/c/Users/x/.cc-panes/a.json` 变成
/// `D:\mnt\c\Users\x\.cc-panes\a.json` → 启动即 `MCP config file not found`。
/// 报错里既不提 Windows 也不提 WSL，看着像我们拼错了路径（实际路径两侧都对）。
///
/// 判定顺序（**魔数优先于文件名**）：ELF 头直接放行 → PE 头（`MZ`）拒 →
/// `.exe/.cmd/.bat` 后缀拒 → `/mnt/*` 下「exec 一个 .exe」的 npm shim 拒。
/// 魔数必须压过后缀：`@anthropic-ai/claude-code` 把**原生 Linux ELF** 就叫
/// `bin/claude.exe`（package.json 里 `bin` 无条件指向它），只看后缀会把
/// 唯一能用的那份判成 Windows 程序。反过来 npm 生成的 Windows shim 是
/// `#!/bin/sh` 文本（无魔数），所以还需要 `/mnt/*` + exec-.exe 这条。
/// 纯 JS 的 CLI（如 gemini）shim 走 `exec node .../x.js`，在 WSL 里由 Linux node
/// 执行、路径语义正确，属于**可用**，不能一律按 `/mnt/*` 拒掉。
///
/// 一个候选都不剩就带诊断信息 `exit 127`——宁可显式失败，
/// 也不要静默跑 Windows 版（那是本缺陷的全部成本来源）。
///
/// 第一行是机器可读标记（[`WSL_NATIVE_CLI_MISSING_MARKER`]）：pty-wait 线程据此判定
/// 「原生 CLI 缺失」并发 `nativeCliMissing` 告警。**不能靠 exit code**——实测 127 经
/// `systemd-run --scope` + wsl.exe 到 `process_for_wait.wait()` 时已变成 1。标记行刻意
/// 很短且独占一行：ConPTY 会按终端宽度把长行折行，折在中间的标记就匹配不到了。
fn push_wsl_native_cli_resolution_prelude(remote_parts: &mut Vec<String>, command: &str) {
    remote_parts.push(format!(
        r#"CCPANES_CLI_NAME={cmd}
__ccpanes_is_windows_exe() {{
  case "$(head -c 4 "$1" 2>/dev/null | od -An -tx1 2>/dev/null | tr -d ' \n')" in
    7f454c46*) return 1 ;;
    4d5a*) return 0 ;;
  esac
  case "$1" in
    *.exe|*.EXE|*.cmd|*.CMD|*.bat|*.BAT) return 0 ;;
  esac
  case "$1" in
    /mnt/*)
      if head -c 4096 "$1" 2>/dev/null | grep -qiE '^[[:space:]]*exec[[:space:]].*\.(exe|cmd|bat)' ; then
        return 0
      fi
      ;;
  esac
  return 1
}}
CCPANES_CLI_BIN=""
CCPANES_CLI_REJECTED=""
for __ccpanes_cand in $(type -pa "$CCPANES_CLI_NAME" 2>/dev/null || true); do
  if __ccpanes_is_windows_exe "$__ccpanes_cand"; then
    CCPANES_CLI_REJECTED="$CCPANES_CLI_REJECTED $__ccpanes_cand"
  else
    CCPANES_CLI_BIN="$__ccpanes_cand"
    break
  fi
done
if [ -z "$CCPANES_CLI_BIN" ]; then
  echo "{marker} $CCPANES_CLI_NAME" >&2
  echo "[cc-panes] '$CCPANES_CLI_NAME' 在该 WSL 发行版内没有原生 Linux 版本。" >&2
  if [ -n "$CCPANES_CLI_REJECTED" ]; then
    echo "[cc-panes] PATH 上只找到 Windows 可执行文件（WSL PATH interop 从 Windows 继承）：$CCPANES_CLI_REJECTED" >&2
    echo "[cc-panes] Windows 程序在 WSL 内会把 /mnt/... 参数当成盘符相对路径（如 D:\\mnt\\c\\...），启动必然失败。" >&2
  fi
  echo "[cc-panes] 请在该发行版内安装原生 Linux 版 '$CCPANES_CLI_NAME' 后重试。" >&2
  exit 127
fi"#,
        cmd = shell_escape_posix(command),
        marker = WSL_NATIVE_CLI_MISSING_MARKER,
    ));
}

/// 原生 CLI 解析失败时脚本打到 stderr 的机器可读标记，后跟 CLI 名。
/// 与 [`detect_native_cli_missing`] 配对；改任一边必须同步另一边。
pub(crate) const WSL_NATIVE_CLI_MISSING_MARKER: &str = "[cc-panes:native-cli-missing]";

/// 从会话输出尾部判定「WSL 内没有原生 Linux 版 CLI」，返回缺失的 CLI 名。
///
/// 只认 [`WSL_NATIVE_CLI_MISSING_MARKER`] 开头的整行（允许前导空白与 CR）；
/// 人类可读的那几行诊断文案不参与判定——它们会随文案调整、会被 ConPTY 折行。
pub(crate) fn detect_native_cli_missing(output_tail: &[String]) -> Option<String> {
    output_tail.iter().rev().find_map(|line| {
        let trimmed = line.trim_matches(|ch: char| ch.is_whitespace() || ch == '\r');
        let rest = trimmed.strip_prefix(WSL_NATIVE_CLI_MISSING_MARKER)?;
        let name = rest.split_whitespace().next()?;
        Some(name.trim_matches('\'').to_string())
    })
}

/// 给 `nativeCliMissing` 告警的一行修复命令（在 WSL 发行版内执行）。
/// 只列有把握的官方安装方式；其余 CLI 给出通用提示，不猜包名。
pub(crate) fn native_cli_install_hint(cli_name: &str) -> String {
    match cli_name {
        "claude" => "npm i -g @anthropic-ai/claude-code".to_string(),
        "codex" => "npm i -g @openai/codex".to_string(),
        "gemini" => "npm i -g @google/gemini-cli".to_string(),
        "opencode" => "npm i -g opencode-ai".to_string(),
        "grok" => "npm i -g @vibe-kit/grok-cli".to_string(),
        "cursor-agent" => "curl https://cursor.com/install -fsS | bash".to_string(),
        other => format!("在该 WSL 发行版内安装原生 Linux 版 {other}（当前 PATH 只有 Windows 版）"),
    }
}

#[cfg(windows)]
pub(super) fn windows_path_to_wsl(path: &std::path::Path) -> Option<String> {
    let normalized = path.to_string_lossy().replace('\\', "/");
    let normalized = normalized.strip_prefix("//?/").unwrap_or(&normalized);
    let bytes = normalized.as_bytes();
    if normalized.len() < 3 || !bytes[0].is_ascii_alphabetic() || bytes[1] != b':' {
        return None;
    }

    let mut suffix = normalized[2..].trim_start_matches('/').to_string();
    if suffix.is_empty() {
        return Some(format!("/mnt/{}", (bytes[0] as char).to_ascii_lowercase()));
    }

    suffix = suffix.replace('\\', "/");
    Some(format!(
        "/mnt/{}/{}",
        (bytes[0] as char).to_ascii_lowercase(),
        suffix
    ))
}

#[cfg(not(windows))]
pub(super) fn windows_path_to_wsl(_path: &std::path::Path) -> Option<String> {
    None
}

#[cfg(windows)]
fn translate_wsl_managed_path(path: &str) -> Result<String> {
    windows_path_to_wsl(std::path::Path::new(path)).ok_or_else(|| {
        anyhow!(
            "Failed to translate managed Provider path to WSL path: {}",
            path
        )
    })
}

#[cfg(windows)]
fn translate_wsl_managed_env_value(key: &str, value: &str) -> Result<String> {
    if matches!(
        key,
        "CLAUDE_CONFIG_DIR"
            | "KIMI_SHARE_DIR"
            | "CRUSH_GLOBAL_CONFIG"
            | "CRUSH_GLOBAL_DATA"
            | "OPENCODE_CONFIG"
            | "OPENCODE_TUI_CONFIG"
    ) {
        translate_wsl_managed_path(value)
    } else {
        Ok(value.to_string())
    }
}

#[cfg(windows)]
fn translate_wsl_adapter_arg(arg: &str, data_dir: &std::path::Path) -> Result<String> {
    let path = std::path::Path::new(arg);
    if path.starts_with(data_dir) {
        translate_wsl_managed_path(arg)
    } else {
        Ok(arg.to_string())
    }
}

/// managed 适配器计划：(可选的替换 argv, 追加的环境变量)
#[cfg(windows)]
type WslManagedAdapterPlan = (Option<Vec<String>>, HashMap<String, String>);

#[cfg(windows)]
fn build_wsl_managed_adapter_plan(
    cli_tool: CliTool,
    context: &cc_cli_adapters::CliAdapterContext,
) -> Result<WslManagedAdapterPlan> {
    let result = match cli_tool {
        CliTool::Kimi => Some(cc_cli_adapters::CliToolAdapter::build_command(
            &cc_cli_adapters::KimiAdapter::new(),
            context,
        )?),
        CliTool::Opencode => {
            let config_path =
                cc_cli_adapters::OpenCodeAdapter::new().write_managed_provider_config(context)?;
            return Ok((
                None,
                HashMap::from([(
                    "OPENCODE_CONFIG".to_string(),
                    translate_wsl_managed_path(&config_path)?,
                )]),
            ));
        }
        CliTool::Pi => Some(cc_cli_adapters::CliToolAdapter::build_command(
            &cc_cli_adapters::PiAdapter::new(),
            context,
        )?),
        CliTool::Omp => Some(cc_cli_adapters::CliToolAdapter::build_command(
            &cc_cli_adapters::OmpAdapter::new(),
            context,
        )?),
        _ => return Ok((None, HashMap::new())),
    };

    let Some(result) = result else {
        return Ok((None, HashMap::new()));
    };
    let env = result
        .env_inject
        .into_iter()
        .map(|(key, value)| {
            translate_wsl_managed_env_value(&key, &value).map(|translated| (key, translated))
        })
        .collect::<Result<HashMap<_, _>>>()?;
    let args = result
        .args
        .into_iter()
        .map(|arg| translate_wsl_adapter_arg(&arg, &context.data_dir))
        .collect::<Result<Vec<_>>>()?;
    Ok((Some(args), env))
}

fn wsl_model_id(
    cli_tool: CliTool,
    provider: Option<&cc_cli_adapters::CliProvider>,
    adapter_options: &HashMap<String, serde_json::Value>,
) -> Option<String> {
    let model_id = adapter_options
        .get("__ccpanesModelId")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())?;
    if cli_tool != CliTool::Opencode || model_id.contains('/') {
        return Some(model_id.to_string());
    }

    let provider_key = match provider?.provider_type.as_str() {
        "open_ai" => "openai",
        "anthropic" => "anthropic",
        "opencode" => "opencode",
        _ => return Some(model_id.to_string()),
    };
    Some(format!("{provider_key}/{model_id}"))
}

fn is_simple_toml_key_segment(segment: &str) -> bool {
    !segment.is_empty()
        && segment
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-')
}

fn format_toml_key_segment_for_cli(segment: &str) -> String {
    if is_simple_toml_key_segment(segment) {
        segment.to_string()
    } else {
        serde_json::to_string(segment).unwrap_or_else(|_| {
            format!("\"{}\"", segment.replace('\\', "\\\\").replace('"', "\\\""))
        })
    }
}

pub(super) fn format_toml_value_for_cli(value: &toml::Value) -> String {
    match value {
        toml::Value::String(text) => serde_json::to_string(text).unwrap_or_else(|_| "\"\"".into()),
        toml::Value::Integer(number) => number.to_string(),
        toml::Value::Float(number) => number.to_string(),
        toml::Value::Boolean(flag) => flag.to_string(),
        toml::Value::Datetime(datetime) => datetime.to_string(),
        toml::Value::Array(items) => format!(
            "[{}]",
            items
                .iter()
                .map(format_toml_value_for_cli)
                .collect::<Vec<_>>()
                .join(", ")
        ),
        toml::Value::Table(table) => {
            let mut entries = table
                .iter()
                .map(|(key, value)| {
                    format!(
                        "{} = {}",
                        format_toml_key_segment_for_cli(key),
                        format_toml_value_for_cli(value)
                    )
                })
                .collect::<Vec<_>>();
            entries.sort();
            format!("{{ {} }}", entries.join(", "))
        }
    }
}

impl TerminalService {
    #[cfg(windows)]
    fn write_wsl_launch_script(
        &self,
        session_id: &str,
        label: &str,
        commands: &[String],
    ) -> Result<String> {
        let script_dir = self.app_paths.data_dir().join("wsl-launch");
        std::fs::create_dir_all(&script_dir)?;

        let file_name = format!(
            "{}-{}.sh",
            sanitize_wsl_script_component(label),
            sanitize_wsl_script_component(session_id)
        );
        let script_path = script_dir.join(file_name);
        crate::utils::atomic_file::write_atomic(&script_path, render_wsl_launch_script(commands))?;

        windows_path_to_wsl(&script_path).ok_or_else(|| {
            anyhow!(
                "Failed to translate WSL launch script path to WSL path: {}",
                script_path.display()
            )
        })
    }

    #[cfg(windows)]
    fn build_wsl_script_command(
        &self,
        wsl: &ResolvedWslLaunch,
        session_id: &str,
        label: &str,
        launch_cwd: &str,
        commands: Vec<String>,
    ) -> Result<(String, Vec<String>)> {
        let script_path = self.write_wsl_launch_script(session_id, label, &commands)?;
        let locale = probe_wsl_locale_summary(&wsl.wsl_path, &wsl.distro)
            .unwrap_or_else(|| "unavailable".to_string());
        info!(
            session_id = %session_id,
            distro = %wsl.distro,
            cli = %label,
            locale = %locale,
            cwd_non_ascii = !launch_cwd.is_ascii(),
            "wsl launch diagnostics"
        );
        // W6：scope / nice 前缀只接在 `--` 之后，脚本路径原样不动。
        let mut args = vec!["-d".to_string(), wsl.distro.clone(), "--".to_string()];
        args.extend(wsl.scope_prefix.iter().cloned());
        args.extend([
            "bash".to_string(),
            WSL_BASH_LOGIN_FLAG.to_string(),
            script_path,
        ]);
        Ok((wsl.wsl_path.to_string_lossy().into_owned(), args))
    }

    #[cfg(windows)]
    fn build_wsl_codex_skill_sync_commands(&self) -> Result<Vec<String>> {
        // 源已从「宿主 ~/.codex/skills」改为 CC-Panes 自己的 managed 目录——
        // 宿主侧不再写用户的 CLI Home，旧源在迁移清理后就不存在了。
        // 两者布局相同（`<root>/ccpanes-*/SKILL.md` + 版本戳），故同步逻辑无需改动。
        //
        // docs/110 批 4：改为符号链接到这份目录的 `/mnt/...` 路径，不再拷贝（理由见
        // build_wsl_codex_skill_link_prelude）。
        let source_root = self
            .app_paths
            .builtin_skills_dir()
            .join(crate::services::MANAGED_SKILLS_SUBDIR);
        let source_wsl_path = windows_path_to_wsl(&source_root).ok_or_else(|| {
            anyhow!(
                "Failed to translate Codex bundled skill path to WSL path: {}",
                source_root.display()
            )
        })?;
        let dir_names = collect_wsl_codex_source_dirs(&source_root)?;
        Ok(build_wsl_codex_skill_link_prelude(
            &source_wsl_path,
            &dir_names,
        ))
    }

    #[cfg(windows)]
    fn build_wsl_pi_skill_sync_commands(&self, cli_tool: CliTool) -> Result<Vec<String>> {
        let (managed_base, agent_home_dir) = match cli_tool {
            CliTool::Pi => (
                cc_cli_adapters::PI_MANAGED_STATE_DIR_NAME,
                cc_cli_adapters::PI_AGENT_HOME_DIR,
            ),
            CliTool::Omp => (
                cc_cli_adapters::OMP_MANAGED_STATE_DIR_NAME,
                cc_cli_adapters::OMP_AGENT_HOME_DIR,
            ),
            // Callers gate on the Pi family before invoking this builder.
            other => {
                return Err(anyhow!(
                    "bundled skill sync does not support CLI tool {:?}",
                    other
                ));
            }
        };
        // Publish from CC-Panes' bundled templates into an app-owned staging
        // root. Managed launches must never copy a user's native Skills into
        // their isolated configuration directory.
        let templates_dir = self.effective_sidecar_resource_dir().map(|resource_dir| {
            resource_dir
                .join("resources")
                .join("claude-bundle")
                .join("default-skills")
        });
        let Some(templates_dir) = templates_dir else {
            return Ok(Vec::new());
        };
        let staging_root = self
            .app_paths
            .data_dir()
            .join(managed_base)
            .join("bundled-skills");
        DefaultSkillService::new(templates_dir)
            .inject_pi_skills_to_agent_root(&staging_root, env!("CARGO_PKG_VERSION"));
        let source_root = staging_root.join("skills");
        // The Pi family gets only explicitly compatible bundled Skills. Until
        // at least one exists, avoid a warning on every WSL launch.
        if !source_root.join(VERSION_FILE_NAME).is_file() {
            return Ok(Vec::new());
        }
        let source_wsl_path = windows_path_to_wsl(&source_root).ok_or_else(|| {
            anyhow!(
                "Failed to translate Pi bundled skill path to WSL path: {}",
                source_root.display()
            )
        })?;
        let dir_names = collect_wsl_pi_source_dirs(&source_root)?;
        Ok(build_wsl_pi_skill_sync_prelude(
            &source_wsl_path,
            &dir_names,
            agent_home_dir,
        ))
    }

    #[cfg(windows)]
    pub(super) fn resolve_reachable_wsl_windows_host(
        &self,
        wsl_path: &std::path::Path,
        distro: &str,
        port: u16,
    ) -> Result<String> {
        // 从 **WSL 内部** 探活候选宿主地址，选第一个能连到 orchestrator `/api/health` 的：
        //   1. 127.0.0.1 —— mirrored 网络下 WSL 回环直达宿主
        //   2. 默认网关（`ip route show default`）—— NAT 下即 Windows 宿主的 vEthernet(WSL) IP
        //   3. `/etc/resolv.conf` 的 nameserver —— NAT 下通常也是宿主 IP
        // 必须从 WSL 侧探（而非 Windows 侧），才能真正区分 mirrored / NAT。
        // 探不到（无 bash/timeout 等）则回退 127.0.0.1，保持 mirrored 旧行为、NAT 不更坏。
        // 成功结果按 (distro, port) 缓存 5 分钟，回退值不缓存。
        let cached = WSL_HOST_PROBE_CACHE
            .get_or_init(WslHostProbeCache::new)
            .get_or_probe(distro, port, WSL_HOST_PROBE_CACHE_TTL, || {
                probe_reachable_wsl_windows_host(wsl_path, distro, port)
            });
        match cached {
            Some(host) => {
                info!(distro = %distro, port = %port, host = %host, "resolved reachable WSL→Windows host for MCP");
                Ok(host)
            }
            None => {
                warn!(
                    distro = %distro,
                    port = %port,
                    "could not probe a reachable WSL→Windows host; falling back to 127.0.0.1 (works only under mirrored networking)"
                );
                Ok("127.0.0.1".to_string())
            }
        }
    }

    #[cfg(not(windows))]
    pub(super) fn resolve_reachable_wsl_windows_host(
        &self,
        _wsl_path: &std::path::Path,
        _distro: &str,
        _port: u16,
    ) -> Result<String> {
        Err(anyhow!("WSL launch is only supported on Windows"))
    }

    #[cfg(windows)]
    pub(super) fn resolve_wsl_launch(
        &self,
        wsl: &WslLaunchInfo,
        session_id: &str,
    ) -> Result<ResolvedWslLaunch> {
        let remote_path = wsl.remote_path.trim();
        if remote_path.is_empty() {
            return Err(anyhow!("WSL remote path cannot be empty"));
        }
        let workspace_remote_path = wsl
            .workspace_remote_path
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(ToOwned::to_owned);

        let distro = wsl
            .distro
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(ToOwned::to_owned)
            .or(crate::services::wsl_discovery_service::resolve_default_distro()?)
            .ok_or_else(|| anyhow!("No default WSL distro found"))?;

        let wsl_path = cached_which("wsl.exe")
            .or_else(|_| cached_which("wsl"))
            .map_err(|_| anyhow!("wsl.exe not found in PATH"))?;

        // W6：配额开着才探测 systemd（关着就不为它多跑一次 wsl.exe）。
        let performance = self.settings_service.get_settings().performance;
        let scope = performance
            .wsl_quota_enabled
            .then(|| probe_wsl_systemd_scope(&wsl_path, &distro));
        let plan = plan_wsl_scope(
            performance.wsl_quota_enabled,
            scope.as_ref(),
            session_id,
            performance.wsl_cpu_weight,
            performance.wsl_memory_high_percent,
        );
        if let Some(crate::models::PolicyOutcome::Degraded { reason }) = plan.outcome.as_ref() {
            warn!(session_id = %session_id, distro = %distro, reason = %reason, "wsl quota degraded");
        }

        Ok(ResolvedWslLaunch {
            wsl_path,
            distro,
            remote_path: remote_path.to_string(),
            workspace_remote_path,
            launch_cwd: None,
            windows_host: None,
            scope_prefix: plan.prefix,
            scope_outcome: plan.outcome,
            scope_summary: plan.applied_summary,
        })
    }

    #[cfg(not(windows))]
    pub(super) fn resolve_wsl_launch(
        &self,
        _wsl: &WslLaunchInfo,
        _session_id: &str,
    ) -> Result<ResolvedWslLaunch> {
        Err(anyhow!("WSL launch is only supported on Windows"))
    }

    /// Independent cwd override; project and workspace identities are not mutated.
    #[cfg(windows)]
    pub(super) fn apply_wsl_launch_cwd(
        &self,
        resolved: &mut ResolvedWslLaunch,
        launch_cwd: &str,
    ) -> Result<()> {
        let cwd = resolve_wsl_launch_cwd(launch_cwd, &resolved.distro)?;
        validate_wsl_launch_cwd(resolved, &cwd)?;
        resolved.launch_cwd = Some(cwd);
        Ok(())
    }

    #[cfg(not(windows))]
    pub(super) fn apply_wsl_launch_cwd(
        &self,
        _resolved: &mut ResolvedWslLaunch,
        _launch_cwd: &str,
    ) -> Result<()> {
        Err(anyhow!("WSL launch is only supported on Windows"))
    }

    #[cfg(windows)]
    pub(super) fn ensure_wsl_codex_mcp_registered(
        &self,
        session_id: &str,
        wsl: &ResolvedWslLaunch,
        env_vars: &HashMap<String, String>,
        skip_mcp: bool,
    ) -> Result<()> {
        if skip_mcp {
            info!(
                session_id = %session_id,
                distro = %wsl.distro,
                "create_session: skip_mcp=true, skipping WSL Codex MCP injection"
            );
            return Ok(());
        }

        let (Some(port), Some(_token), Some(windows_host)) = (
            env_vars.get("CC_PANES_API_PORT"),
            env_vars.get("CC_PANES_API_TOKEN"),
            wsl.windows_host.as_deref(),
        ) else {
            warn!(
                session_id = %session_id,
                distro = %wsl.distro,
                has_port = env_vars.contains_key("CC_PANES_API_PORT"),
                has_token = env_vars.contains_key("CC_PANES_API_TOKEN"),
                has_windows_host = wsl.windows_host.is_some(),
                "create_session: missing WSL Codex MCP context, session will start without ccpanes MCP injection"
            );
            return Ok(());
        };

        info!(
            session_id = %session_id,
            distro = %wsl.distro,
            port = %port,
            windows_host = %windows_host,
            "create_session: WSL Codex will inject ccpanes MCP via CLI config"
        );

        Ok(())
    }

    #[cfg(not(windows))]
    pub(super) fn ensure_wsl_codex_mcp_registered(
        &self,
        _session_id: &str,
        _wsl: &ResolvedWslLaunch,
        _env_vars: &HashMap<String, String>,
        _skip_mcp: bool,
    ) -> Result<()> {
        Ok(())
    }

    #[cfg(windows)]
    pub(super) fn build_wsl_shell_command(
        &self,
        wsl: &ResolvedWslLaunch,
    ) -> Result<(String, Vec<String>)> {
        let mut remote_parts = Vec::new();
        if !is_wsl_home_path(wsl.project_cwd()) {
            remote_parts.push(format!("cd {}", Self::shell_escape(wsl.project_cwd())));
        }
        remote_parts.push("exec $SHELL -l".to_string());

        let mut args = vec!["-d".to_string(), wsl.distro.clone(), "--".to_string()];
        args.extend(wsl.scope_prefix.iter().cloned());
        args.extend([
            "bash".to_string(),
            WSL_BASH_EVAL_FLAG.to_string(),
            remote_parts.join(" && "),
        ]);

        Ok((wsl.wsl_path.to_string_lossy().into_owned(), args))
    }

    #[cfg(not(windows))]
    pub(super) fn build_wsl_shell_command(
        &self,
        _wsl: &ResolvedWslLaunch,
    ) -> Result<(String, Vec<String>)> {
        unreachable!("WSL launch is only supported on Windows")
    }

    #[cfg(windows)]
    #[allow(clippy::too_many_arguments)]
    /// WSL 内注册 ccpanes MCP 的前置命令（`grok mcp add`）。
    ///
    /// 用 CLI 自己的子命令而不是宿主侧写 `~/.grok/config.toml`：后者要 wslpath + UNC
    /// 跨系统写文件，而 `grok mcp add -t http -s user` 让 grok 自己写自己的配置。
    ///
    /// **`--` 分隔符是必须的**：`grok mcp add` 的 `[ARGS]...` 会吞掉后续 flag
    /// （--help 明写「Place them after `--`」），不加会让 `-t`/`-s` 落到 server 参数里。
    ///
    /// 所有取值都过 `shell_escape`，**不含任何 `$(...)` 命令替换**——经 wsl.exe argv
    /// 传递的脚本一旦含 `"$(cmd arg)"` 会被静默搅坏（见 CLAUDE.md 的 argv 引号坑）。
    ///
    pub(super) fn build_wsl_supported_cli_command(
        &self,
        wsl: &ResolvedWslLaunch,
        cli_tool: CliTool,
        session_id: &str,
        env_vars: &mut HashMap<String, String>,
        provider_env: &HashMap<String, String>,
        provider: Option<&cc_cli_adapters::CliProvider>,
        resume_id: Option<&str>,
        issued_session_id: Option<&str>,
        append_system_prompt: Option<&str>,
        initial_prompt: Option<&str>,
        skip_mcp: bool,
        yolo_mode: bool,
        adapter_options: &HashMap<String, serde_json::Value>,
        shared_mcp_urls: &HashMap<String, String>,
        workspace_injection: &WslWorkspaceInjection,
    ) -> Result<(String, Vec<String>)> {
        let command = match cli_tool {
            CliTool::Claude => "claude",
            CliTool::Gemini => "gemini",
            CliTool::Kimi => "kimi",
            CliTool::Opencode => "opencode",
            CliTool::Cursor => "cursor-agent",
            CliTool::Grok => "grok",
            CliTool::Pi => "pi",
            CliTool::Omp => "omp",
            CliTool::Jcode => "jcode",
            CliTool::Antigravity => "agy",
            CliTool::Kiro => "kiro-cli",
            CliTool::Fx => "fx",
            CliTool::Muse => "muse",
            CliTool::Freehand => cc_cli_adapters::FREEHAND_EXECUTABLE,
            other => {
                return Err(anyhow!(
                    "WSL generic launch does not support CLI tool {:?}",
                    other
                ));
            }
        };
        // The Pi family shares one launch contract; only the state roots differ.
        let (pi_managed_base, pi_agent_home_dir): (&'static str, &'static str) = match cli_tool {
            CliTool::Pi => (
                cc_cli_adapters::PI_MANAGED_STATE_DIR_NAME,
                cc_cli_adapters::PI_AGENT_HOME_DIR,
            ),
            CliTool::Omp => (
                cc_cli_adapters::OMP_MANAGED_STATE_DIR_NAME,
                cc_cli_adapters::OMP_AGENT_HOME_DIR,
            ),
            _ => ("", ""),
        };
        let pi_family = !pi_managed_base.is_empty();

        let workspace_remote_path = wsl
            .workspace_remote_path
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty());
        let launch_cwd = wsl.cli_cwd();
        let mut adapter_args = None;
        // The Pi family has a provider-specific environment contract. Do not
        // carry the generic CC-Panes Provider map into its launch: it can
        // contain values such as CODEX_API_KEY or OPENAI_BASE_URL that these
        // CLIs do not use.
        let mut managed_env = if pi_family {
            HashMap::new()
        } else {
            provider_env
                .iter()
                .map(|(key, value)| {
                    translate_wsl_managed_env_value(key, value)
                        .map(|translated| (key.clone(), translated))
                })
                .collect::<Result<HashMap<_, _>>>()?
        };
        let mut pi_forwarded_env_keys = Vec::new();

        if pi_family && provider.is_some() {
            TerminalService::clear_managed_pi_environment(env_vars, cli_tool);
            remove_wsl_env_forwarding(
                env_vars,
                crate::services::managed_provider_conflict_env_keys(cli_tool),
            );
        }

        // The Pi family always goes through its adapter in WSL, including
        // native mode: provider/model/thinking are command arguments, while
        // the native Linux binary is resolved later by the WSL prelude.
        // OpenCode 不走这里：它的 Provider 与 MCP、提示词写进同一份每会话配置（见下）。
        if (provider.is_some() && cli_tool != CliTool::Opencode) || pi_family {
            let provider_context = cc_cli_adapters::CliAdapterContext {
                session_id: session_id.to_string(),
                project_path: wsl.remote_path.clone(),
                workspace_path: workspace_remote_path.map(str::to_string),
                provider: provider.cloned(),
                // Do not resolve a Windows executable while preparing a Linux
                // command. The generated command is discarded here; only
                // adapter-owned args/env are retained.
                executable_override: pi_family.then(|| format!("__ccpanes_wsl_{command}__")),
                adapter_options: adapter_options.clone(),
                resume_id: resume_id.map(str::to_string),
                issued_session_id: issued_session_id.map(str::to_string),
                skip_mcp: true,
                skip_ccpanes_mcp: true,
                yolo_mode,
                append_system_prompt: pi_family
                    .then(|| append_system_prompt.map(str::to_string))
                    .flatten(),
                initial_prompt: initial_prompt.map(str::to_string),
                orchestrator_port: None,
                orchestrator_token: None,
                launch_id: None,
                data_dir: self.app_paths.data_dir().to_path_buf(),
                shared_mcp_urls: HashMap::new(),
                shared_mcp_stdio: Default::default(),
                shared_mcp_remote: Default::default(),
                hub_covered_mcp_servers: Vec::new(),
                allowed_mcp_server_ids: Vec::new(),
                disable_unlisted_mcp_servers: false,
                // 该 context 只用于解析 provider 环境变量，不产出启动参数
                skill_mount_paths: Vec::new(),
                workspace_mcp_servers: Default::default(),
            };

            let (args, mut env) = build_wsl_managed_adapter_plan(cli_tool, &provider_context)?;
            adapter_args = args;
            if pi_family {
                if provider.is_some() {
                    // The adapter is built on Windows, so replace its local
                    // state paths with Linux paths before forwarding the
                    // managed environment to WSL.
                    configure_managed_pi_wsl_state(
                        &mut env,
                        session_id,
                        pi_managed_base,
                        pi_agent_home_dir,
                    );
                }
                // Pi-family adapter credentials must reach bash as process
                // environment values, never as `export KEY='secret'` lines in
                // the persisted launch script. WSLENV /u keeps the value out
                // of argv too.
                pi_forwarded_env_keys = env.keys().cloned().collect();
                for (key, value) in env {
                    env_vars.insert(key, value);
                }
                forward_wsl_env_vars(env_vars, &pi_forwarded_env_keys);
            } else {
                for (key, value) in env {
                    managed_env.insert(key, value);
                }
            }
        }

        if cli_tool == CliTool::Opencode {
            // docs/110 批 4：与本机同一个 adapter 生成每会话 `OPENCODE_CONFIG`（ccpanes + 共享 +
            // 工作空间层 HTTP MCP、提示词回退、Provider），宿主路径与回环地址再换成 guest 可用的形态。
            let context =
                super::wsl_opencode::wsl_opencode_context(super::wsl_opencode::WslOpencodeInputs {
                    session_id,
                    project_path: &wsl.remote_path,
                    workspace_path: workspace_remote_path,
                    provider,
                    adapter_options,
                    resume_id,
                    append_system_prompt,
                    initial_prompt,
                    yolo_mode,
                    skip_ccpanes_mcp: skip_mcp,
                    env_vars: &*env_vars,
                    windows_host: wsl.windows_host.as_deref(),
                    shared_mcp_urls,
                    workspace_http_servers: &workspace_injection.mcp_http_servers,
                    data_dir: self.app_paths.data_dir().to_path_buf(),
                });
            if let Some(config_path) =
                cc_cli_adapters::OpenCodeAdapter::new().write_wsl_session_config(&context)?
            {
                let mut config: serde_json::Value =
                    serde_json::from_slice(&std::fs::read(&config_path)?)?;
                super::wsl_opencode::rewrite_opencode_config_for_wsl(
                    &mut config,
                    &|host: &str| windows_path_to_wsl(Path::new(host)),
                    wsl.windows_host.as_deref(),
                )?;
                std::fs::write(&config_path, serde_json::to_vec_pretty(&config)?)?;
                managed_env.insert(
                    "OPENCODE_CONFIG".to_string(),
                    translate_wsl_managed_path(&config_path)?,
                );
            }
        }

        let mut remote_parts = Vec::new();
        if pi_family {
            push_wsl_provider_env_unsets_except(
                &mut remote_parts,
                cli_tool,
                provider.is_some(),
                &pi_forwarded_env_keys,
            );
        } else {
            push_wsl_provider_env_unsets(&mut remote_parts, cli_tool, provider.is_some());
        }
        push_wsl_env_exports(&mut remote_parts, &managed_env);
        push_wsl_ccpanes_env_exports(&mut remote_parts, env_vars);
        push_wsl_cli_color_env_exports(&mut remote_parts, env_vars);
        push_wsl_perf_env_exports(&mut remote_parts, env_vars);
        let managed_pi = pi_family && provider.is_some();
        if managed_pi {
            remote_parts.extend(build_wsl_managed_pi_cleanup_prelude(
                session_id,
                pi_managed_base,
            ));
        }
        if cli_tool == CliTool::Claude {
            // effort → 思考预算（与本地 claude.rs 的 env_inject 通道对齐；WSL 分支
            // 不走 CliAdapterContext，改为 remote 端 export 注入）
            if let Some(tokens) = cc_cli_adapters::effort_from_options(adapter_options)
                .and_then(|effort| cc_cli_adapters::claude_max_thinking_tokens(&effort))
            {
                remote_parts.push(format!("export MAX_THINKING_TOKENS={tokens}"));
            }
            // 旧版本会把 ~/.claude/commands/ccpanes 的 .md 拷进发行版内。宿主侧已停止
            // 生成该目录（内置能力改为 skill + 按会话挂载），源不复存在，故同步取消。
            // 内置 / 工作空间 skill 现在通过 `--plugin-dir /mnt/...` 挂载（见下方 cli_args）。
        }
        if cli_tool == CliTool::Jcode {
            // effort → jcode 推理档位（与本地 jcode.rs 的 env_inject 通道对齐；
            // WSL 分支改为 remote 端 export 注入）。取值经 effort_from_options
            // 白名单过滤（low..max），无需再转义。
            if let Some(effort) = cc_cli_adapters::effort_from_options(adapter_options) {
                remote_parts.push(format!("export JCODE_ANTHROPIC_REASONING_EFFORT={effort}"));
                remote_parts.push(format!("export JCODE_OPENAI_REASONING_EFFORT={effort}"));
            }
        }
        if matches!(cli_tool, CliTool::Pi | CliTool::Omp) {
            match self.build_wsl_pi_skill_sync_commands(cli_tool) {
                Ok(mut commands) => remote_parts.append(&mut commands),
                Err(error) => warn!(
                    distro = wsl.distro,
                    error = %error,
                    "build_wsl_supported_cli_command: failed to prepare bundled Pi skill sync; continuing without sync"
                ),
            }
        }
        if !is_wsl_home_path(launch_cwd) {
            remote_parts.push(format!("cd {}", Self::shell_escape(launch_cwd)));
        }

        // 需要 `$CCPANES_CLI_BIN` 的前置命令：登记在此，待解析前置块下发后再 push。
        let mut mcp_register_command: Option<String> = None;
        let mut cli_args = adapter_args.unwrap_or_default();
        if !cli_args.iter().any(|arg| arg == "--model") {
            if let Some(model_id) = wsl_model_id(cli_tool, provider, adapter_options) {
                cli_args.push("--model".to_string());
                cli_args.push(model_id);
            }
        }
        if cli_tool == CliTool::Claude {
            cc_cli_adapters::push_claude_session_args(
                &mut cli_args,
                adapter_options,
                resume_id,
                issued_session_id,
            )?;
            if workspace_remote_path.is_some()
                && workspace_remote_path != Some(wsl.remote_path.as_str())
            {
                cli_args.push("--add-dir".to_string());
                cli_args.push(wsl.remote_path.clone());
            }
            if !skip_mcp {
                if let Some(config_path) = self.write_wsl_claude_mcp_config(
                    session_id,
                    wsl,
                    env_vars,
                    adapter_options,
                    shared_mcp_urls,
                    &workspace_injection.mcp_http_servers,
                )? {
                    cli_args.push("--mcp-config".to_string());
                    cli_args.push(config_path);
                }
            }
            // 隔离：与本机 claude.rs 同口径（docs/110 批 3）。guest 自己 `~/.claude.json` 里被启动档
            // 选中的 server 在宿主侧合并不进来，会随 strict 一起被挡掉（docs/110 批 4 记录的降级）。
            if workspace_injection.isolate_mcp {
                cli_args.push("--strict-mcp-config".to_string());
            }
            // 内置 + 工作空间 skill：宿主目录对 WSL 直接可读（/mnt/…），与本机一样按会话挂载。
            for plugin_dir in &workspace_injection.claude_plugin_dirs {
                cli_args.push("--plugin-dir".to_string());
                cli_args.push(plugin_dir.clone());
            }
            if let Some(prompt) = append_system_prompt {
                cli_args.push("--append-system-prompt".to_string());
                cli_args.push(prompt.to_string());
            }
            if yolo_mode {
                cli_args.push("--dangerously-skip-permissions".to_string());
            }
            // adapter_options：verbose / maxTurns / extraArgs（与本地 claude.rs 对齐，
            // extraArgs 必须在 `--` 分隔符之前）
            if cc_cli_adapters::verbose_from_options(adapter_options) {
                cli_args.push("--verbose".to_string());
            }
            if let Some(max_turns) = cc_cli_adapters::max_turns_from_options(adapter_options) {
                cli_args.push("--max-turns".to_string());
                cli_args.push(max_turns.to_string());
            }
            cli_args.extend(cc_cli_adapters::extra_args_from_options(adapter_options));
            if let Some(prompt) = initial_prompt {
                cli_args.push("--".to_string());
                cli_args.push(prompt.to_string());
            }
        } else if cli_tool == CliTool::Pi {
            // Pi's adapter already owns provider/model/thinking/trust/session,
            // system prompt, extra args, and the initial prompt.
        } else if cli_tool == CliTool::Kimi && provider.is_none() {
            if workspace_remote_path.is_some()
                && workspace_remote_path != Some(wsl.remote_path.as_str())
            {
                cli_args.push("--add-dir".to_string());
                cli_args.push(wsl.remote_path.clone());
            }
            if let Some(prompt) = initial_prompt {
                cli_args.push(prompt.to_string());
            }
        } else if cli_tool == CliTool::Opencode {
            // opencode 的位置参数是 [project]（启动目录）：prompt 必须走 --prompt，
            // 否则启动即报 "Failed to change directory to <prompt>" 退出。
            // resume 与本地 opencode.rs 对齐（--session <id>）。
            if let Some(resume_id) = resume_id {
                cli_args.push("--session".to_string());
                cli_args.push(resume_id.to_string());
            }
            if let Some(prompt) = initial_prompt {
                cli_args.push("--prompt".to_string());
                cli_args.push(prompt.to_string());
            }
        } else if cli_tool == CliTool::Cursor {
            // 与本地 cursor.rs 对齐：trust / workspace / yolo(--force) / extraArgs / prompt
            if !cli_args.iter().any(|arg| arg == "--trust") {
                cli_args.push("--trust".to_string());
            }
            if !cli_args.iter().any(|arg| arg == "--workspace") {
                cli_args.push("--workspace".to_string());
                cli_args.push(launch_cwd.to_string());
            }
            if !cli_args.iter().any(|arg| arg == "--approve-mcps") {
                cli_args.push("--approve-mcps".to_string());
            }
            if let Some(resume_id) = resume_id {
                cli_args.push("--resume".to_string());
                cli_args.push(resume_id.to_string());
            }
            if yolo_mode
                && !cli_args
                    .iter()
                    .any(|arg| arg == "--force" || arg == "--yolo")
            {
                cli_args.push("--force".to_string());
            }
            cli_args.extend(cc_cli_adapters::extra_args_from_options(adapter_options));
            if let Some(prompt) = initial_prompt {
                cli_args.push(prompt.to_string());
            }
        } else if cli_tool == CliTool::Grok {
            // MCP：Grok 无 per-launch override 通道，注入面只有 config.toml。
            // 但它自带 `grok mcp add`（实机 0.2.101 确认），由 CLI 自己写 WSL 内的
            // ~/.grok/config.toml——比宿主侧 wslpath + UNC 写文件干净得多，
            // 且避开了跨系统路径转换与文件锁。作为启动前置命令下发。
            if !skip_mcp {
                // 注意：这条命令引用 `$CCPANES_CLI_BIN`，而该变量由后面的
                // push_wsl_native_cli_resolution_prelude 才定义——必须**延后**到
                // 解析前置块之后再下发，此处只登记。
                mcp_register_command =
                    wsl_grok_mcp_register_command(wsl.windows_host.as_deref(), env_vars);
                if mcp_register_command.is_none() {
                    warn!(
                        session_id = %session_id,
                        distro = %wsl.distro,
                        "wsl grok: incomplete MCP context, session starts without ccpanes MCP"
                    );
                }
            }
            if let Some(resume_id) = resume_id {
                cli_args.push("--resume".to_string());
                cli_args.push(resume_id.to_string());
            } else if let Some(issued) = issued_session_id {
                // 新会话由 CC-Panes 发号（与本地 grok.rs build_command 一致）
                cli_args.push("--session-id".to_string());
                cli_args.push(issued.to_string());
            }
            if let Some(prompt) = append_system_prompt {
                cli_args.push("--rules".to_string());
                cli_args.push(prompt.to_string());
            }
            if yolo_mode {
                cli_args.push("--always-approve".to_string());
            }
            // per-launch 参数：与本地 grok.rs build_command 同口径
            // （effort/maxTurns 有原生 flag，verbose 无对应项故不映射）
            if let Some(effort) = cc_cli_adapters::effort_from_options(adapter_options) {
                cli_args.push("--reasoning-effort".to_string());
                cli_args.push(effort);
            }
            if let Some(max_turns) = cc_cli_adapters::max_turns_from_options(adapter_options) {
                cli_args.push("--max-turns".to_string());
                cli_args.push(max_turns.to_string());
            }
            cli_args.extend(cc_cli_adapters::extra_args_from_options(adapter_options));
            // [PROMPT] 位置参数必须排在所有 option 之后
            if let Some(prompt) = initial_prompt {
                cli_args.push(prompt.to_string());
            }
        } else if cli_tool == CliTool::Jcode {
            // 与本地 jcode.rs build_command 同口径：--no-update 确定性启动；
            // managed anthropic/proxy 钉 anthropic-api 通道（凭证走前面已
            // export 的通用 Provider env）。TUI 不接受位置参数 prompt，
            // initial_prompt 显式忽略；effort 已在 remote_parts 以 export 注入。
            cli_args.push("--no-update".to_string());
            if provider.is_some_and(|provider| {
                matches!(provider.provider_type.as_str(), "anthropic" | "proxy")
            }) {
                cli_args.push("--provider".to_string());
                cli_args.push("anthropic-api".to_string());
            }
            if let Some(resume_id) = resume_id {
                cli_args.push("--resume".to_string());
                cli_args.push(resume_id.to_string());
            }
            cli_args.extend(cc_cli_adapters::extra_args_from_options(adapter_options));
        } else if cli_tool == CliTool::Antigravity {
            // 本机 antigravity.rs build_command 的子集：供应商 / 续接 / YOLO / extraArgs / 初始 prompt。
            // 系统提示词、项目 hooks、推理强度、多目录、详细输出只在本机生效（每会话 staging 与
            // 设置读取都在宿主侧），这里显式丢弃并记日志（docs/122「运行时」）。
            let dropped: Vec<&str> = [
                (append_system_prompt.is_some(), "systemPrompt"),
                (
                    cc_cli_adapters::effort_from_options(adapter_options).is_some(),
                    "effort",
                ),
                (
                    cc_cli_adapters::verbose_from_options(adapter_options),
                    "verbose",
                ),
            ]
            .into_iter()
            .filter_map(|(present, name)| present.then_some(name))
            .collect();
            if !dropped.is_empty() {
                tracing::info!(
                    dropped = ?dropped,
                    "antigravity: WSL launch ignores local-only options"
                );
            }
            // 初始 prompt 必须走 --prompt-interactive：位置参数语义未文档化，
            // 而 -p 是 headless print 模式，跑完即退。
            // 密钥账号：`GEMINI_API_KEY` 已随通用 Provider env export，这里打开 Gemini API 直连；
            // 登录账号在 WSL 下已被 `validate_provider_runtime` 拒绝。
            cli_args.extend(cc_cli_adapters::antigravity_provider_args(provider));
            if let Some(resume_id) = resume_id {
                cli_args.push(cc_cli_adapters::ANTIGRAVITY_RESUME_FLAG.to_string());
                cli_args.push(resume_id.to_string());
            }
            if yolo_mode {
                cli_args.push(cc_cli_adapters::ANTIGRAVITY_YOLO_FLAG.to_string());
            }
            cli_args.extend(cc_cli_adapters::extra_args_from_options(adapter_options));
            if let Some(prompt) = initial_prompt.filter(|prompt| !prompt.trim().is_empty()) {
                cli_args.push(cc_cli_adapters::ANTIGRAVITY_INITIAL_PROMPT_FLAG.to_string());
                cli_args.push(prompt.to_string());
            }
        } else if cli_tool == CliTool::Freehand {
            // 与本地 freehand.rs 同一个参数构造（`freehand_launch_args`）：resume / provider
            // （--provider/--api-base/--api-key-env，密钥走前面已 export 的通用 Provider env）→
            // model → effort → extraArgs → 位置参数首条消息。上面通用逻辑推的 `--model` 由它
            // 重新给出，这里整体替换，避免出现两次。Windows 上 Freehand 只能跑在 WSL 里。
            let model = wsl_model_id(cli_tool, provider, adapter_options);
            cli_args = cc_cli_adapters::freehand_launch_args(
                provider,
                model.as_deref(),
                adapter_options,
                resume_id,
                initial_prompt,
            )?;
        } else if matches!(cli_tool, CliTool::Kiro | CliTool::Fx | CliTool::Muse) {
            // 与本地 kiro.rs / fx.rs / muse.rs 同口径：裸启动 + extraArgs 透传；
            // initial_prompt 只走官方文档给出的交互入口（kiro `chat <INPUT>`），
            // fx / muse 没有该入口则忽略。
            let initial_prompt = initial_prompt
                .map(str::trim)
                .filter(|prompt| !prompt.is_empty());
            if cli_tool == CliTool::Kiro && initial_prompt.is_some() {
                cli_args.push("chat".to_string());
            }
            cli_args.extend(cc_cli_adapters::extra_args_from_options(adapter_options));
            if let Some(prompt) = initial_prompt.filter(|_| cli_tool == CliTool::Kiro) {
                cli_args.push(prompt.to_string());
            }
        } else if let Some(prompt) = initial_prompt {
            cli_args.push(prompt.to_string());
        }

        let escaped_cli_args = cli_args
            .iter()
            .map(|arg| Self::shell_escape(arg))
            .collect::<Vec<_>>()
            .join(" ");
        push_wsl_native_cli_resolution_prelude(&mut remote_parts, command);
        // `$CCPANES_CLI_BIN` 到这里才有值，登记的前置命令现在才能下发。
        if let Some(register) = mcp_register_command {
            remote_parts.push(register);
        }
        remote_parts.push(if escaped_cli_args.is_empty() {
            if managed_pi {
                "\"$CCPANES_CLI_BIN\"".to_string()
            } else {
                "exec \"$CCPANES_CLI_BIN\"".to_string()
            }
        } else if managed_pi {
            format!("\"$CCPANES_CLI_BIN\" {}", escaped_cli_args)
        } else {
            format!("exec \"$CCPANES_CLI_BIN\" {}", escaped_cli_args)
        });

        self.build_wsl_script_command(wsl, session_id, command, launch_cwd, remote_parts)
    }

    #[cfg(not(windows))]
    #[allow(clippy::too_many_arguments)]
    pub(super) fn build_wsl_supported_cli_command(
        &self,
        _wsl: &ResolvedWslLaunch,
        _cli_tool: CliTool,
        _session_id: &str,
        _env_vars: &mut HashMap<String, String>,
        _provider_env: &HashMap<String, String>,
        _provider: Option<&cc_cli_adapters::CliProvider>,
        _resume_id: Option<&str>,
        _issued_session_id: Option<&str>,
        _append_system_prompt: Option<&str>,
        _initial_prompt: Option<&str>,
        _skip_mcp: bool,
        _yolo_mode: bool,
        _adapter_options: &HashMap<String, serde_json::Value>,
        _shared_mcp_urls: &HashMap<String, String>,
        _workspace_injection: &WslWorkspaceInjection,
    ) -> Result<(String, Vec<String>)> {
        unreachable!("WSL launch is only supported on Windows")
    }

    #[cfg(windows)]
    fn write_wsl_claude_mcp_config(
        &self,
        session_id: &str,
        wsl: &ResolvedWslLaunch,
        env_vars: &HashMap<String, String>,
        adapter_options: &HashMap<String, serde_json::Value>,
        shared_mcp_urls: &HashMap<String, String>,
        workspace_http_servers: &[(String, String)],
    ) -> Result<Option<String>> {
        let proxy = super::wsl_mcp_proxy::invocation(
            adapter_options,
            self.app_paths.data_dir(),
            env_vars.get("CC_PANES_LAUNCH_ID").map(String::as_str),
        )?;
        let http_endpoint = if proxy.is_none() {
            match (
                env_vars.get("CC_PANES_API_PORT"),
                env_vars.get("CC_PANES_API_TOKEN"),
                wsl.windows_host.as_deref(),
            ) {
                (Some(port), Some(token), Some(windows_host)) => Some((port, token, windows_host)),
                _ => {
                    warn!(
                        distro = %wsl.distro,
                        has_port = env_vars.contains_key("CC_PANES_API_PORT"),
                        has_token = env_vars.contains_key("CC_PANES_API_TOKEN"),
                        has_windows_host = wsl.windows_host.is_some(),
                        "write_wsl_claude_mcp_config: incomplete MCP context, skipping WSL Claude MCP config"
                    );
                    return Ok(None);
                }
            }
        } else {
            None
        };

        let (file_name, config_path, wsl_config_path) =
            wsl_claude_mcp_config_paths(self.app_paths.data_dir(), session_id)?;

        cc_cli_adapters::mcp_config_lifecycle::collect_retired_configs(
            self.app_paths.data_dir(),
            &file_name,
        );
        let ccpanes = if let Some(proxy) = proxy {
            serde_json::json!({
                "type": "stdio",
                "command": proxy.command,
                "args": proxy.args,
            })
        } else {
            let (port, token, windows_host) = http_endpoint.expect("HTTP endpoint checked above");
            let mut url = build_wsl_mcp_url(windows_host, port, token);
            if let Some(launch_id) = env_vars.get("CC_PANES_LAUNCH_ID") {
                url.push_str("&launchId=");
                url.push_str(launch_id);
            }
            serde_json::json!({
                "type": "http",
                "url": url,
                "headers": {
                    "Authorization": format!("Bearer {}", token)
                }
            })
        };
        // 共享 MCP → 工作空间 / 项目层 HTTP MCP → ccpanes：后者覆盖前者，ccpanes 名字永远保留。
        let mut servers = serde_json::Map::new();
        let http_entries = shared_mcp_urls
            .iter()
            .map(|(name, url)| (name.as_str(), url.as_str()))
            .chain(
                workspace_http_servers
                    .iter()
                    .map(|(name, url)| (name.as_str(), url.as_str())),
            );
        for (name, url) in http_entries {
            if name == "ccpanes" {
                continue;
            }
            let url = wsl
                .windows_host
                .as_deref()
                .map(|host| rewrite_local_mcp_url_for_wsl(url, host))
                .unwrap_or_else(|| url.to_string());
            servers.insert(
                name.to_string(),
                serde_json::json!({ "type": "http", "url": url }),
            );
        }
        servers.insert("ccpanes".to_string(), ccpanes);
        let config = serde_json::json!({ "mcpServers": servers });

        cc_cli_adapters::mcp_config_lifecycle::prepare_config(&config_path)?;
        std::fs::write(&config_path, serde_json::to_string_pretty(&config)?)?;

        Ok(Some(wsl_config_path))
    }

    #[cfg(not(windows))]
    fn write_wsl_claude_mcp_config(
        &self,
        _session_id: &str,
        _wsl: &ResolvedWslLaunch,
        _env_vars: &HashMap<String, String>,
        _adapter_options: &HashMap<String, serde_json::Value>,
        _shared_mcp_urls: &HashMap<String, String>,
        _workspace_http_servers: &[(String, String)],
    ) -> Result<Option<String>> {
        unreachable!("WSL launch is only supported on Windows")
    }

    #[cfg(windows)]
    #[allow(clippy::too_many_arguments)]
    pub(super) fn build_wsl_command(
        &self,
        wsl: &ResolvedWslLaunch,
        session_id: &str,
        env_vars: &HashMap<String, String>,
        provider_env: &HashMap<String, String>,
        provider: Option<&cc_cli_adapters::CliProvider>,
        resume_id: Option<&str>,
        append_system_prompt: Option<&str>,
        initial_prompt: Option<&str>,
        skip_mcp: bool,
        shared_mcp_urls: &HashMap<String, String>,
        allowed_mcp_server_ids: &[String],
        disable_unlisted_mcp_servers: bool,
        _selected_mcp_config_toml: &str,
        yolo_mode: bool,
        adapter_options: &HashMap<String, serde_json::Value>,
        workspace_injection: &WslWorkspaceInjection,
    ) -> Result<(String, Vec<String>)> {
        let mut remote_parts = Vec::new();
        let mut provider_env = provider_env.clone();
        let mut codex_args = Vec::new();
        cc_cli_adapters::CodexAdapter::push_provider_overrides(
            &mut codex_args,
            &mut provider_env,
            provider,
        );
        // 分层原生配置：与本机 codex.rs 同一份 `-c` 叶子（core 已合并）
        codex_args.extend(cc_cli_adapters::native_codex_config_args(adapter_options));
        push_wsl_provider_env_unsets(&mut remote_parts, CliTool::Codex, provider.is_some());
        push_wsl_env_exports(&mut remote_parts, &provider_env);
        push_wsl_ccpanes_env_exports(&mut remote_parts, env_vars);
        push_wsl_cli_color_env_exports(&mut remote_parts, env_vars);
        push_wsl_perf_env_exports(&mut remote_parts, env_vars);
        push_wsl_codex_mcp_isolation_prelude(
            &mut remote_parts,
            disable_unlisted_mcp_servers,
            allowed_mcp_server_ids,
        );
        match self.build_wsl_codex_skill_sync_commands() {
            Ok(mut commands) => remote_parts.append(&mut commands),
            Err(error) => warn!(
                distro = %wsl.distro,
                error = %error,
                "build_wsl_command: failed to prepare bundled Codex skill sync; continuing without sync"
            ),
        }
        if let Some(prefix) = workspace_injection.codex_workspace_link_prefix.as_deref() {
            remote_parts.append(&mut build_wsl_codex_workspace_skill_link_prelude(
                prefix,
                &workspace_injection.codex_workspace_skills,
            ));
        }

        let codex_path = "codex";

        if !skip_mcp {
            let proxy = super::wsl_mcp_proxy::invocation(
                adapter_options,
                self.app_paths.data_dir(),
                env_vars.get("CC_PANES_LAUNCH_ID").map(String::as_str),
            )?;
            let mut ccpanes_configured = true;
            if let Some(proxy) = proxy.as_ref() {
                super::wsl_mcp_proxy::push_codex_overrides(&mut codex_args, proxy);
            } else if let (Some(port), Some(token), Some(windows_host)) = (
                env_vars.get("CC_PANES_API_PORT"),
                env_vars.get("CC_PANES_API_TOKEN"),
                wsl.windows_host.as_deref(),
            ) {
                // token 不进 argv：URL 不带 `?token=`，改由 Codex 从环境变量读 bearer
                // （`bearer_token_env_var`，0.161 实机 `codex mcp add --help` 已列出）。
                // 变量本身由 terminal_service 经 WSLENV 透传进 guest。
                let _ = token;
                push_codex_ccpanes_mcp_overrides(
                    &mut codex_args,
                    windows_host,
                    port,
                    env_vars.get("CC_PANES_LAUNCH_ID").map(String::as_str),
                );
            } else {
                ccpanes_configured = false;
                warn!(
                    distro = %wsl.distro,
                    has_port = env_vars.contains_key("CC_PANES_API_PORT"),
                    has_token = env_vars.contains_key("CC_PANES_API_TOKEN"),
                    has_windows_host = wsl.windows_host.is_some(),
                    "build_wsl_command: skipping ccpanes MCP CLI override because WSL MCP context is incomplete"
                );
            }
            if ccpanes_configured && yolo_mode {
                codex_args.push("-c".to_string());
                codex_args.push(cc_cli_adapters::CCPANES_TOOLS_AUTO_APPROVE_OVERRIDE.to_string());
            }

            // 共享 MCP 在前、工作空间 / 项目层 HTTP MCP 在后：同名时后者覆盖（越窄越赢）。
            let http_servers = shared_mcp_urls
                .iter()
                .map(|(name, url)| (name.as_str(), url.as_str()))
                .chain(
                    workspace_injection
                        .mcp_http_servers
                        .iter()
                        .map(|(name, url)| (name.as_str(), url.as_str())),
                );
            for (name, url) in http_servers {
                let mcp_url = wsl
                    .windows_host
                    .as_deref()
                    .map(|host| rewrite_local_mcp_url_for_wsl(url, host))
                    .unwrap_or_else(|| url.to_string());
                codex_args.push("-c".to_string());
                codex_args.push(format!(
                    "mcp_servers.{}.url={}",
                    format_toml_key_segment_for_cli(name),
                    format_toml_value_for_cli(&toml::Value::String(mcp_url))
                ));
            }

            // 关闭用户全局未列出的 plugins（plugins 是 stable feature，默认开）。
            // marketplaces 非 config section、用户 config 通常无此段，无需处理。
            if disable_unlisted_mcp_servers {
                codex_args.push("--disable".to_string());
                codex_args.push("plugins".to_string());
            }
        } else {
            codex_args.push("-c".to_string());
            codex_args.push("mcp_servers.ccpanes.enabled=false".to_string());
        }

        // CC_PANES_API_TOKEN 不再以 `export` 写进落盘的启动脚本：terminal_service 已把它
        // 列进 WSLENV（与 CC_PANES_API_PORT / BASE_URL 一起）直接透传进 guest 进程环境，
        // hook 与 bearer_token_env_var 都从那里读。脚本里留一份等于把 token 写到 NTFS 上
        // （chmod 600 在 drvfs 无效）。

        if !is_wsl_home_path(wsl.project_cwd()) {
            codex_args.push("-C".to_string());
            codex_args.push(wsl.project_cwd().to_string());
        }
        push_codex_developer_instructions_arg(&mut codex_args, append_system_prompt);
        // 标题带 thread-id：CC-Panes 从 PTY 输出的 OSC 标题序列解析确定性 resume id
        // （与本地 codex.rs push_terminal_title_override 保持一致）
        codex_args.push("-c".to_string());
        codex_args.push(r#"tui.terminal_title=["activity","project","thread-id"]"#.to_string());
        // 屏幕模式：与本地 codex.rs 对齐（默认 fullscreen，adapterOptions.screenMode 可覆盖）
        cc_cli_adapters::CodexAdapter::push_screen_mode_override(&mut codex_args, adapter_options);
        // 轻量 / 低配：与本地 codex.rs 对齐（开关由 terminal_service 从 [performance] 注入 options）
        cc_cli_adapters::CodexAdapter::push_tui_perf_overrides(&mut codex_args, adapter_options);
        // effort → `-c model_reasoning_effort=<v>`（max 映射 xhigh，与本地 codex.rs 对齐）。
        // `-c` 必须在 resume 子命令之前 → 放在 append_codex_resume_args 前。
        if let Some(effort) = cc_cli_adapters::effort_from_options(adapter_options)
            .and_then(|effort| cc_cli_adapters::codex_reasoning_effort(&effort))
        {
            codex_args.push("-c".to_string());
            codex_args.push(format!("model_reasoning_effort={effort}"));
        }
        if yolo_mode {
            push_codex_yolo_mode_arg(&mut codex_args);
        }
        if let Some(model_id) = wsl_model_id(CliTool::Codex, provider, adapter_options) {
            codex_args.push("--model".to_string());
            codex_args.push(model_id);
        }
        // extraArgs 追加在 resume 子命令 / positional prompt 之前
        codex_args.extend(cc_cli_adapters::extra_args_from_options(adapter_options));
        // resume 前预检：codex 会话库里若已无该 id 的 rollout 文件（被存错/从未落盘/v4 抓错），
        // 拿它去 `codex resume <id>` 会被 codex 拒绝并秒退 → pane 半残。此时回退为开新会话。
        // fail-open：仅在"确定不存在"时丢弃 resume；检查本身失败则保留，避免误伤。
        let effective_resume_id = match resume_id {
            Some(id)
                if super::osc_resume_capture::codex_rollout_exists(
                    id,
                    Some(wsl.distro.as_str()),
                ) == Some(false) =>
            {
                warn!(
                    distro = %wsl.distro,
                    resume_id = %id,
                    "codex resume target missing in ~/.codex/sessions; launching fresh session"
                );
                if let Some(emitter) = self.emitter.read().clone() {
                    super::osc_resume_capture::emit_resume_downgrade_warning(
                        &emitter, session_id, id, "wsl",
                    );
                }
                None
            }
            other => other,
        };
        cc_cli_adapters::push_codex_session_args(
            &mut codex_args,
            adapter_options,
            effective_resume_id,
        )?;
        append_codex_resume_args(&mut codex_args, None, initial_prompt);

        let escaped_codex_args = codex_args
            .iter()
            .map(|arg| Self::shell_escape(arg))
            .collect::<Vec<_>>()
            .join(" ");
        // $CCPANES_CODEX_MCP_DISABLE 由 prelude 填充为「-c mcp_servers.X.enabled=false ...」，
        // 需未转义地展开（多个 token），且必须在 resume 子命令之前 → 紧跟 codex 之后。
        push_wsl_native_cli_resolution_prelude(&mut remote_parts, codex_path);
        remote_parts.push(format!(
            "exec \"$CCPANES_CLI_BIN\" $CCPANES_CODEX_MCP_DISABLE {}",
            escaped_codex_args
        ));

        // 日志脱敏：exec 行含 MCP token / developer_instructions / prompt
        let final_exec_log = {
            let mut text = cc_cli_adapters::mask_token_values(
                remote_parts.last().map(String::as_str).unwrap_or(""),
            );
            for secret in [append_system_prompt, initial_prompt].into_iter().flatten() {
                if !secret.is_empty() {
                    text = text.replace(secret, "<prompt>");
                }
            }
            if text.chars().count() > 600 {
                let prefix: String = text.chars().take(600).collect();
                text = format!("{prefix}…");
            }
            text
        };
        info!(
            session_id = %session_id,
            distro = %wsl.distro,
            remote_path = %wsl.remote_path,
            resume_id = ?resume_id,
            final_exec = %final_exec_log,
            "codex(wsl): build_wsl_command result"
        );

        self.build_wsl_script_command(wsl, session_id, "codex", wsl.project_cwd(), remote_parts)
    }

    #[cfg(not(windows))]
    #[allow(clippy::too_many_arguments)]
    pub(super) fn build_wsl_command(
        &self,
        _wsl: &ResolvedWslLaunch,
        _session_id: &str,
        _env_vars: &HashMap<String, String>,
        _provider_env: &HashMap<String, String>,
        _provider: Option<&cc_cli_adapters::CliProvider>,
        _resume_id: Option<&str>,
        _append_system_prompt: Option<&str>,
        _initial_prompt: Option<&str>,
        _skip_mcp: bool,
        _shared_mcp_urls: &HashMap<String, String>,
        _allowed_mcp_server_ids: &[String],
        _disable_unlisted_mcp_servers: bool,
        _selected_mcp_config_toml: &str,
        _yolo_mode: bool,
        _adapter_options: &HashMap<String, serde_json::Value>,
        _workspace_injection: &WslWorkspaceInjection,
    ) -> Result<(String, Vec<String>)> {
        unreachable!("WSL launch is only supported on Windows")
    }
}

#[cfg(test)]
mod tests {
    #[cfg(windows)]
    use super::build_wsl_managed_adapter_plan;
    #[cfg(windows)]
    use super::push_wsl_perf_env_exports;
    #[cfg(windows)]
    use super::wsl_host_probe_bash_arg;
    use super::WslHostProbeCache;
    use super::{
        append_codex_resume_args, detect_native_cli_missing, native_cli_install_hint,
        push_codex_ccpanes_mcp_overrides, push_codex_developer_instructions_arg,
        push_codex_yolo_mode_arg, push_wsl_codex_mcp_isolation_prelude,
        push_wsl_native_cli_resolution_prelude, render_wsl_launch_script,
        wsl_grok_mcp_register_command, wsl_host_probe_script, wsl_model_id,
        WSL_NATIVE_CLI_MISSING_MARKER,
    };
    #[cfg(windows)]
    use super::{
        build_wsl_managed_pi_cleanup_prelude, build_wsl_managed_pi_cleanup_script,
        build_wsl_pi_skill_sync_prelude, collect_wsl_codex_source_dirs, collect_wsl_pi_source_dirs,
        configure_managed_pi_wsl_state, forward_wsl_env_vars, push_wsl_provider_env_unsets,
        push_wsl_provider_env_unsets_except, remove_wsl_env_forwarding, ResolvedWslLaunch,
        WslManagedPiStateCleanup, VERSION_FILE_NAME,
    };
    use super::{
        parse_systemd_scope_probe, plan_wsl_scope, WslScopeProbeCache, WslSystemdScope,
        WSL_SCOPE_PROBE_NEGATIVE_TTL, WSL_SCOPE_PROBE_POSITIVE_TTL, WSL_SYSTEMD_PROBE_SCRIPT,
    };
    #[cfg(windows)]
    use super::{windows_path_to_wsl, wsl_claude_mcp_config_paths};
    use crate::models::CliTool;
    use cc_cli_adapters::CliProvider;
    use std::collections::HashMap;
    use std::fs;
    use std::path::{Path, PathBuf};

    fn unique_temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "cc-panes-wsl-codex-{}-{}",
            name,
            uuid::Uuid::new_v4()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn remove_dir(path: &Path) {
        let _ = fs::remove_dir_all(path);
    }

    fn grok_mcp_env() -> HashMap<String, String> {
        HashMap::from([
            ("CC_PANES_API_PORT".to_string(), "14300".to_string()),
            ("CC_PANES_API_TOKEN".to_string(), "tok-123".to_string()),
        ])
    }

    /// 标记行是 pty-wait 线程判定「原生 CLI 缺失」的唯一依据：必须独占一行、位于
    /// 人类文案之前，且与 `detect_native_cli_missing` 的解析严格配对。
    #[test]
    fn native_cli_resolution_prelude_prints_machine_marker_before_human_text() {
        let mut parts = Vec::new();
        push_wsl_native_cli_resolution_prelude(&mut parts, "claude");
        let script = parts.join("\n");
        let marker_line = format!("echo \"{WSL_NATIVE_CLI_MISSING_MARKER} $CCPANES_CLI_NAME\" >&2");
        let marker_at = script.find(&marker_line).expect("marker echo present");
        let human_at = script
            .find("没有原生 Linux 版本")
            .expect("human text present");
        assert!(marker_at < human_at);
        assert!(script.contains("exit 127"));
    }

    #[test]
    fn detect_native_cli_missing_matches_marker_line_only() {
        let tail = vec![
            "some earlier output".to_string(),
            format!("  {WSL_NATIVE_CLI_MISSING_MARKER} claude\r"),
            "[cc-panes] 'claude' 在该 WSL 发行版内没有原生 Linux 版本。".to_string(),
        ];
        assert_eq!(detect_native_cli_missing(&tail).as_deref(), Some("claude"));

        // 只有人类文案、没有标记行：不判定（文案会改、会被 ConPTY 折行）
        let human_only =
            vec!["[cc-panes] 'claude' 在该 WSL 发行版内没有原生 Linux 版本。".to_string()];
        assert_eq!(detect_native_cli_missing(&human_only), None);
        assert_eq!(detect_native_cli_missing(&[]), None);
        // 标记不在行首（被别的输出拼在同一行）不算
        let mid_line = vec![format!("prompt> {WSL_NATIVE_CLI_MISSING_MARKER} codex")];
        assert_eq!(detect_native_cli_missing(&mid_line), None);
    }

    #[test]
    fn native_cli_install_hint_knows_official_packages_and_falls_back() {
        assert_eq!(
            native_cli_install_hint("claude"),
            "npm i -g @anthropic-ai/claude-code"
        );
        assert_eq!(native_cli_install_hint("codex"), "npm i -g @openai/codex");
        assert!(native_cli_install_hint("kimi").contains("kimi"));
    }

    /// token 不进 argv（L2-6 / A5）：URL 只带 launchId，认证改 bearer_token_env_var。
    #[test]
    fn codex_ccpanes_mcp_overrides_keep_token_out_of_argv() {
        let mut args = Vec::new();
        push_codex_ccpanes_mcp_overrides(&mut args, "172.20.0.1", "14300", Some("proj-1"));
        let joined = args.join(" ");
        assert!(
            !joined.contains("token="),
            "argv must not carry the token: {joined}"
        );
        assert!(joined
            .contains("mcp_servers.ccpanes.url=\"http://172.20.0.1:14300/mcp?launchId=proj-1\""));
        assert!(joined.contains("mcp_servers.ccpanes.bearer_token_env_var=\"CC_PANES_API_TOKEN\""));
        assert!(joined.contains("mcp_servers.ccpanes.enabled=true"));
        assert!(joined.contains("mcp_servers.ccpanes.enabled_tools="));

        let mut no_launch = Vec::new();
        push_codex_ccpanes_mcp_overrides(&mut no_launch, "127.0.0.1", "1", None);
        assert!(no_launch
            .iter()
            .any(|arg| arg == "mcp_servers.ccpanes.url=\"http://127.0.0.1:1/mcp\""));
    }

    #[test]
    fn wsl_grok_mcp_register_uses_cli_subcommand_with_double_dash() {
        let command = wsl_grok_mcp_register_command(Some("172.20.0.1"), &grok_mcp_env()).unwrap();

        assert!(command.contains("mcp add ccpanes"));
        assert!(command.contains("-t http"));
        assert!(command.contains("-s user"));
        // `--` 不可省：grok mcp add 的 [ARGS]... 会吞掉后续内容（--help 明写）
        assert!(command.contains(" -- "));
        assert!(command.contains("http://172.20.0.1:14300/mcp?token=tok-123"));
        // 注册失败不得阻断会话启动
        assert!(command.ends_with("|| true"));
    }

    /// 经 wsl.exe argv 传递的脚本含 `$(...)` 会被静默搅坏（CLAUDE.md 的 argv 引号坑），
    /// 且最险的形态是 exit 0 但输出坏数据——这条把「不含命令替换」钉成断言。
    #[test]
    fn wsl_grok_mcp_register_has_no_command_substitution() {
        let command = wsl_grok_mcp_register_command(Some("172.20.0.1"), &grok_mcp_env()).unwrap();

        assert!(!command.contains("$("));
        assert!(!command.contains('`'));
    }

    #[test]
    fn wsl_grok_mcp_register_needs_complete_context() {
        // 缺 host / port / token 任一项都不能拼出半个 URL 去注册
        assert!(wsl_grok_mcp_register_command(None, &grok_mcp_env()).is_none());
        assert!(wsl_grok_mcp_register_command(Some("172.20.0.1"), &HashMap::new()).is_none());
        assert!(wsl_grok_mcp_register_command(
            Some("172.20.0.1"),
            &HashMap::from([("CC_PANES_API_PORT".to_string(), "14300".to_string())]),
        )
        .is_none());
    }

    /// 该命令引用 `$CCPANES_CLI_BIN`，必须排在 native CLI 解析前置块**之后**，
    /// 否则变量未赋值、展开成空串——实现时踩过一次，用断言钉住顺序。
    #[test]
    fn wsl_grok_mcp_register_runs_after_cli_resolution() {
        let mut parts = Vec::new();
        push_wsl_native_cli_resolution_prelude(&mut parts, "grok");
        let resolution_end = parts.len();
        parts.push(wsl_grok_mcp_register_command(Some("172.20.0.1"), &grok_mcp_env()).unwrap());

        let script = parts.join("\n");
        let assign = script.find("CCPANES_CLI_BIN=").unwrap();
        let usage = script.find("mcp add ccpanes").unwrap();
        assert!(
            assign < usage,
            "register command must follow the resolution prelude"
        );
        assert!(resolution_end > 0);
    }

    #[test]
    fn wsl_model_id_uses_raw_id_for_standard_clis() {
        let options = HashMap::from([(
            "__ccpanesModelId".to_string(),
            serde_json::json!("claude-sonnet-4-6"),
        )]);

        assert_eq!(
            wsl_model_id(CliTool::Claude, None, &options).as_deref(),
            Some("claude-sonnet-4-6")
        );
    }

    #[test]
    fn wsl_model_id_qualifies_opencode_once() {
        let provider = CliProvider {
            provider_type: "open_ai".to_string(),
            ..Default::default()
        };
        let mut options =
            HashMap::from([("__ccpanesModelId".to_string(), serde_json::json!("gpt-5.4"))]);

        assert_eq!(
            wsl_model_id(CliTool::Opencode, Some(&provider), &options).as_deref(),
            Some("openai/gpt-5.4")
        );

        options.insert(
            "__ccpanesModelId".to_string(),
            serde_json::json!("custom/gpt-5.4"),
        );
        assert_eq!(
            wsl_model_id(CliTool::Opencode, Some(&provider), &options).as_deref(),
            Some("custom/gpt-5.4")
        );
    }

    /// 回归锁：WSL runtimeKind + Windows 数据目录时，写文件的路径与传给 CLI 的
    /// `--mcp-config` 参数路径必须**各自**是正确形式（Windows / `/mnt/...`）。
    /// 曾经的失效形态不是这里算错，而是参数被 Windows 版 CLI 消费（见下一个测试）。
    #[test]
    #[cfg(windows)]
    fn wsl_claude_mcp_config_paths_returns_both_forms() {
        let session_id = "be317953-fd5f-4fd5-8732-69297a883c46";
        let data_dir = Path::new(r"C:\Users\tester\.cc-panes");

        let (file_name, windows_path, wsl_path) =
            wsl_claude_mcp_config_paths(data_dir, session_id).unwrap();

        assert_eq!(
            file_name,
            format!("wsl-claude-mcp-{}.json", session_id),
            "文件名必须带 wsl- 前缀，与本地 mcp-<id>.json 区分"
        );
        // 宿主侧：写文件用的必须是 Windows 路径
        assert_eq!(windows_path, data_dir.join(&file_name));
        // WSL 侧：传给 CLI 的必须是 /mnt/<drive>/... 且不含反斜杠
        assert_eq!(
            wsl_path,
            format!("/mnt/c/Users/tester/.cc-panes/{}", file_name)
        );
        assert!(!wsl_path.contains('\\'));
        // 两者不是同一个字符串——把任一形式喂给另一侧都会 "config file not found"
        assert_ne!(wsl_path, windows_path.to_string_lossy());
    }

    /// 会话 id 里的路径穿越字符必须在文件名层被过滤掉，不能逃出 data_dir。
    #[test]
    #[cfg(windows)]
    fn wsl_claude_mcp_config_paths_sanitizes_session_id() {
        let data_dir = Path::new(r"C:\Users\tester\.cc-panes");
        let (file_name, windows_path, _) =
            wsl_claude_mcp_config_paths(data_dir, r"..\..\evil id").unwrap();
        assert_eq!(file_name, "wsl-claude-mcp-evilid.json");
        assert_eq!(windows_path.parent().unwrap(), data_dir);
    }

    #[test]
    fn codex_workspace_slug_is_safe_for_link_names() {
        use super::codex_workspace_slug;
        assert_eq!(codex_workspace_slug("ERP Workspace"), "erp-workspace");
        let chinese = codex_workspace_slug("化工平台");
        assert!(chinese.starts_with("u") && chinese.len() == 9, "{chinese}");
        assert_ne!(chinese, codex_workspace_slug("另一个工作空间"));
        assert_eq!(codex_workspace_slug("__a--b__"), "a-b");
    }

    /// 工作空间层进 WSL 的子集：只留 HTTP MCP、按 allowed 过滤；skill 目录翻成 /mnt 路径并建链接。
    #[test]
    #[cfg(windows)]
    fn wsl_workspace_injection_keeps_http_only_and_translates_skill_dirs() {
        use super::WslWorkspaceInjection;
        let tmp = tempfile::TempDir::new().unwrap();
        let ws_root = tmp.path().join("skills");
        std::fs::create_dir_all(ws_root.join("skills").join("review")).unwrap();
        std::fs::write(ws_root.join("skills").join("review").join("SKILL.md"), "x").unwrap();
        std::fs::create_dir_all(ws_root.join("skills").join("no-skill-md")).unwrap();

        let mut servers = std::collections::BTreeMap::new();
        servers.insert(
            "docs".to_string(),
            serde_json::json!({ "type": "http", "url": "http://127.0.0.1:3100/mcp" }),
        );
        servers.insert(
            "local-stdio".to_string(),
            serde_json::json!({ "command": "npx", "args": [] }),
        );
        servers.insert(
            "blocked".to_string(),
            serde_json::json!({ "url": "http://x/mcp" }),
        );

        let builtin = tmp.path().join("builtin");
        let mounts = vec![
            builtin.to_string_lossy().into_owned(),
            ws_root.to_string_lossy().into_owned(),
        ];
        let injection = WslWorkspaceInjection::build(
            &servers,
            &["docs".to_string()],
            true,
            &mounts,
            Some(&ws_root),
            Some("ERP Workspace"),
        );
        assert_eq!(
            injection.mcp_http_servers,
            vec![("docs".to_string(), "http://127.0.0.1:3100/mcp".to_string())]
        );
        assert_eq!(injection.claude_plugin_dirs.len(), 2);
        assert!(injection.claude_plugin_dirs[0].starts_with("/mnt/"));
        assert_eq!(
            injection.codex_workspace_link_prefix.as_deref(),
            Some("ccpanes-ws-erp-workspace-")
        );
        assert_eq!(injection.codex_workspace_skills.len(), 1);
        assert_eq!(
            injection.codex_workspace_skills[0].0,
            "ccpanes-ws-erp-workspace-review"
        );
        assert!(injection.codex_workspace_skills[0]
            .1
            .ends_with("/skills/skills/review"));

        // 不隔离时 blocked 也放行；工作空间根没挂载时不建链接
        let open = WslWorkspaceInjection::build(
            &servers,
            &[],
            false,
            &mounts[..1],
            Some(&ws_root),
            Some("erp"),
        );
        assert_eq!(open.mcp_http_servers.len(), 2);
        assert!(open.codex_workspace_skills.is_empty());
    }

    #[test]
    #[cfg(windows)]
    fn codex_workspace_skill_link_prelude_only_touches_symlinks() {
        use super::build_wsl_codex_workspace_skill_link_prelude;
        let lines = build_wsl_codex_workspace_skill_link_prelude(
            "ccpanes-ws-erp-",
            &[(
                "ccpanes-ws-erp-review".to_string(),
                "/mnt/c/ws/skills/review".to_string(),
            )],
        );
        let script = lines.join("\n");
        assert!(script.contains("[ -L \"$CCPANES_WS_LINK\" ] && [ ! -e \"$CCPANES_WS_LINK\" ]"));
        assert!(script.contains("ln -sfn '/mnt/c/ws/skills/review'"));
        // 真实目录（非链接）存在时不覆盖
        assert!(script.contains("|| [ -L \"$CCPANES_WSL_CODEX_SKILLS\"/'ccpanes-ws-erp-review' ]"));
        assert!(!script.contains("rm -rf"));
    }

    /// UNC / verbatim 前缀也要能翻成 /mnt 形式（data_dir 可能是 `\\?\C:\...`）。
    #[test]
    #[cfg(windows)]
    fn windows_path_to_wsl_handles_verbatim_prefix() {
        assert_eq!(
            windows_path_to_wsl(Path::new(r"\\?\D:\04_workspace_rust\cc-book")).unwrap(),
            "/mnt/d/04_workspace_rust/cc-book"
        );
        assert_eq!(windows_path_to_wsl(Path::new(r"C:\")).unwrap(), "/mnt/c");
        // 非盘符路径（UNC 主机名等）无法翻译 → None，调用方报错而不是拼出垃圾路径
        assert!(windows_path_to_wsl(Path::new(r"\\wsl.localhost\Ubuntu\home")).is_none());
    }

    #[cfg(windows)]
    fn managed_adapter_context(
        data_dir: PathBuf,
        provider_type: &str,
    ) -> cc_cli_adapters::CliAdapterContext {
        cc_cli_adapters::CliAdapterContext {
            session_id: format!("wsl-{provider_type}"),
            project_path: "/home/test/project".to_string(),
            workspace_path: None,
            provider: Some(cc_cli_adapters::CliProvider {
                id: format!("{provider_type}-provider"),
                name: format!("{provider_type} Provider"),
                provider_type: provider_type.to_string(),
                api_key: Some("wsl-test-secret".to_string()),
                base_url: Some("https://provider.example.test/v1".to_string()),
                region: None,
                project_id: None,
                aws_profile: None,
                config_dir: None,
                codex_wire_api: None,
                is_default: false,
                disable_telemetry: false,
            }),
            executable_override: Some(format!("{provider_type}-test")),
            adapter_options: HashMap::new(),
            resume_id: None,
            issued_session_id: None,
            skip_mcp: true,
            skip_ccpanes_mcp: true,
            yolo_mode: false,
            append_system_prompt: None,
            initial_prompt: None,
            orchestrator_port: None,
            orchestrator_token: None,
            launch_id: None,
            data_dir,
            shared_mcp_urls: HashMap::new(),
            shared_mcp_stdio: Default::default(),
            shared_mcp_remote: Default::default(),
            hub_covered_mcp_servers: Vec::new(),
            allowed_mcp_server_ids: Vec::new(),
            disable_unlisted_mcp_servers: false,
            skill_mount_paths: Vec::new(),
            workspace_mcp_servers: Default::default(),
        }
    }

    #[test]
    #[cfg(windows)]
    fn wsl_kimi_managed_plan_uses_kimi_model_env_without_config_file() {
        // Kimi Code 没有 `--config-file`（docs/110 批 3）：托管 Provider 走 `KIMI_MODEL_*`。
        let dir = unique_temp_dir("kimi-managed-plan");
        let mut context = managed_adapter_context(dir.clone(), "kimi");
        context.adapter_options.insert(
            "__ccpanesModelId".to_string(),
            serde_json::json!("kimi-for-coding"),
        );

        let (args, env) = build_wsl_managed_adapter_plan(CliTool::Kimi, &context).unwrap();
        let args = args.unwrap();

        assert!(!args.iter().any(|arg| arg == "--config-file"));
        assert_eq!(
            env.get("KIMI_MODEL_NAME").map(String::as_str),
            Some("kimi-for-coding")
        );
        assert!(!env.contains_key("KIMI_SHARE_DIR"));
        assert!(!args.iter().any(|arg| arg.contains("wsl-test-secret")));
        remove_dir(&dir);
    }

    #[test]
    #[cfg(windows)]
    fn wsl_opencode_managed_plan_writes_selected_provider_config() {
        let dir = unique_temp_dir("opencode-managed-plan");
        let context = managed_adapter_context(dir.clone(), "opencode");

        let (args, env) = build_wsl_managed_adapter_plan(CliTool::Opencode, &context).unwrap();

        assert!(args.is_none());
        assert!(env
            .get("OPENCODE_CONFIG")
            .is_some_and(|path| path.starts_with("/mnt/")));
        let content = fs::read_to_string(
            dir.join("cli-adapters/opencode")
                .join(&context.session_id)
                .join("opencode.json"),
        )
        .unwrap();
        let config: serde_json::Value = serde_json::from_str(&content).unwrap();
        assert_eq!(
            config["provider"]["opencode"]["options"]["baseURL"],
            "https://provider.example.test/v1"
        );
        remove_dir(&dir);
    }

    /// WSL 启动必须解析到**原生 Linux** CLI：PATH interop 会把 Windows 的 npm shim
    /// （`exec .../claude.exe`）带进 WSL，它以 Windows 进程运行会把 `/mnt/c/...`
    /// 参数解析成 `D:\mnt\c\...`，启动即失败且错误信息不提 WSL。
    #[test]
    fn native_cli_resolution_prelude_rejects_windows_executables() {
        let mut parts = Vec::new();
        push_wsl_native_cli_resolution_prelude(&mut parts, "claude");
        let script = parts.join("\n");

        assert!(script.contains("CCPANES_CLI_NAME='claude'"));
        // 枚举 PATH 上的全部候选，而不是只取第一个
        assert!(script.contains(r#"type -pa "$CCPANES_CLI_NAME""#));
        // ELF 魔数放行必须排在后缀判定之前：claude 的原生 Linux 二进制就叫 claude.exe
        let elf_at = script
            .find("7f454c46*) return 1")
            .expect("ELF 放行分支缺失");
        let suffix_at = script
            .find("*.exe|*.EXE|*.cmd|*.CMD|*.bat|*.BAT")
            .expect("后缀拒绝分支缺失");
        assert!(elf_at < suffix_at, "ELF 魔数判定必须压过 .exe 后缀判定");
        // 其余两条排除信号：PE 头 / /mnt 下 exec 一个 .exe 的 shim
        assert!(script.contains("4d5a*) return 0"));
        assert!(script.contains(r"\.(exe|cmd|bat)"));
        // 一个候选都不剩 → 显式失败，绝不静默回退到 Windows 版
        assert!(script.contains("exit 127"));
        assert!(script.contains("CCPANES_CLI_REJECTED"));
    }

    #[test]
    fn native_cli_resolution_prelude_escapes_command_name() {
        let mut parts = Vec::new();
        push_wsl_native_cli_resolution_prelude(&mut parts, "cursor-agent");
        assert!(parts[0].starts_with("CCPANES_CLI_NAME='cursor-agent'\n"));
    }

    #[test]
    #[cfg(windows)]
    fn launch_cwd_override_translates_paths_without_rewriting_identity() {
        assert_eq!(
            super::resolve_wsl_launch_cwd(r"D:\repo with space", "Ubuntu").unwrap(),
            "/mnt/d/repo with space"
        );
        assert_eq!(
            super::resolve_wsl_launch_cwd(r"\\wsl.localhost\Ubuntu\home\u\repo", "Ubuntu").unwrap(),
            "/home/u/repo"
        );
        assert_eq!(
            super::resolve_wsl_launch_cwd("/tmp/has'quote$(literal)", "Ubuntu").unwrap(),
            "/tmp/has'quote$(literal)"
        );
        for bad in [
            "",
            "~/repo",
            "relative",
            "D:relative",
            "//server/share",
            "\n/tmp",
            r"\\wsl$\Debian\tmp",
        ] {
            assert!(
                super::resolve_wsl_launch_cwd(bad, "Ubuntu").is_err(),
                "{bad}"
            );
        }
        let mut wsl = ResolvedWslLaunch {
            wsl_path: PathBuf::from("wsl.exe"),
            distro: "Ubuntu".into(),
            remote_path: "/project".into(),
            workspace_remote_path: Some("/workspace".into()),
            launch_cwd: None,
            windows_host: None,
            scope_prefix: Vec::new(),
            scope_outcome: None,
            scope_summary: None,
        };
        assert_eq!(wsl.cli_cwd(), "/workspace");
        assert_eq!(wsl.project_cwd(), "/project"); // Codex already used project -C.
        wsl.launch_cwd = Some("/worktree".into());
        assert_eq!(
            wsl.launch_cwd_host_path().as_deref(),
            Some(r"\\wsl.localhost\Ubuntu\worktree")
        );
        assert_eq!(wsl.cli_cwd(), "/worktree");
        assert_eq!(wsl.project_cwd(), "/worktree");
        assert_eq!(wsl.remote_path, "/project");
        assert_eq!(wsl.workspace_remote_path.as_deref(), Some("/workspace"));
    }

    #[test]
    fn cleanup_session_mcp_configs_retires_claude_and_removes_own_launch_artifacts() {
        let dir = unique_temp_dir("mcp-cleanup");
        let sid = "11111111-aaaa-bbbb-cccc-222222222222";
        let other = "33333333-dddd-eeee-ffff-444444444444";
        for name in [
            format!("mcp-{}.json", sid),
            format!("wsl-claude-mcp-{}.json", sid),
            format!("mcp-{}.json", other),
            format!("wsl-claude-mcp-{}.json", other),
            "mcp-orchestrator.json".to_string(),
        ] {
            fs::write(dir.join(name), "{}").unwrap();
        }
        fs::create_dir_all(dir.join("wsl-launch")).unwrap();
        fs::write(
            dir.join("wsl-launch").join(format!("claude-{sid}.sh")),
            "secret",
        )
        .unwrap();
        fs::write(
            dir.join("wsl-launch").join(format!("codex-{other}.sh")),
            "other",
        )
        .unwrap();
        let kimi_configs = dir.join("cli-adapters").join("kimi").join("configs");
        fs::create_dir_all(&kimi_configs).unwrap();
        fs::write(kimi_configs.join(format!("{sid}.json")), "secret").unwrap();
        let opencode_session = dir.join("cli-adapters").join("opencode").join(sid);
        fs::create_dir_all(&opencode_session).unwrap();
        fs::write(opencode_session.join("opencode.json"), "secret").unwrap();

        super::cleanup_session_mcp_configs(&dir, sid);

        assert!(dir.join(format!("mcp-{}.json", sid)).exists());
        assert!(dir.join(format!("mcp-{}.json.retired", sid)).exists());
        assert!(dir.join(format!("wsl-claude-mcp-{}.json", sid)).exists());
        assert!(dir
            .join(format!("wsl-claude-mcp-{}.json.retired", sid))
            .exists());
        assert!(dir.join(format!("mcp-{}.json", other)).exists());
        assert!(dir.join(format!("wsl-claude-mcp-{}.json", other)).exists());
        assert!(dir.join("mcp-orchestrator.json").exists());
        assert!(!dir
            .join("wsl-launch")
            .join(format!("claude-{sid}.sh"))
            .exists());
        assert!(dir
            .join("wsl-launch")
            .join(format!("codex-{other}.sh"))
            .exists());
        assert!(!kimi_configs.join(format!("{sid}.json")).exists());
        assert!(!opencode_session.exists());
        remove_dir(&dir);
    }

    #[cfg(windows)]
    #[test]
    fn wsl_provider_conflicts_are_unset_only_for_managed_mode() {
        let mut native = Vec::new();
        push_wsl_provider_env_unsets(&mut native, crate::models::CliTool::Claude, false);
        assert!(native.is_empty());

        let mut managed = Vec::new();
        push_wsl_provider_env_unsets(&mut managed, crate::models::CliTool::Claude, true);
        assert!(managed
            .iter()
            .any(|line| line == "unset CLAUDE_CODE_USE_BEDROCK"));
        assert!(!managed.iter().any(|line| line.contains("test-secret")));
    }

    #[cfg(windows)]
    #[test]
    fn pi_managed_env_uses_wslenv_and_preserves_the_selected_key() {
        let mut env = HashMap::from([
            (
                "WSLENV".to_string(),
                "CC_PANES_CLI_TOOL:OPENAI_API_KEY/p:OPENAI_BASE_URL/u".to_string(),
            ),
            (
                "OPENAI_API_KEY".to_string(),
                "wsl-managed-secret".to_string(),
            ),
        ]);
        let forwarded = vec!["OPENAI_API_KEY".to_string()];

        remove_wsl_env_forwarding(
            &mut env,
            crate::services::managed_provider_conflict_env_keys(CliTool::Pi),
        );
        forward_wsl_env_vars(&mut env, &forwarded);

        let wslenv = env.get("WSLENV").expect("WSLENV is set");
        assert_eq!(wslenv, "CC_PANES_CLI_TOOL:OPENAI_API_KEY/u");
        assert!(!wslenv.contains("wsl-managed-secret"));

        let mut script = Vec::new();
        push_wsl_provider_env_unsets_except(&mut script, CliTool::Pi, true, &forwarded);
        assert!(!script.iter().any(|line| line == "unset OPENAI_API_KEY"));
        assert!(script.iter().any(|line| line == "unset CODEX_API_KEY"));
        assert!(!render_wsl_launch_script(&script).contains("wsl-managed-secret"));
    }

    #[test]
    fn cleanup_session_mcp_configs_ignores_empty_or_hostile_session_id() {
        let dir = unique_temp_dir("mcp-cleanup-hostile");
        // 全部字符被 sanitize 过滤 → 空文件名，直接返回不动任何文件
        super::cleanup_session_mcp_configs(&dir, "../..");
        super::cleanup_session_mcp_configs(&dir, "");
        remove_dir(&dir);
    }

    #[test]
    fn systemd_probe_parsing_covers_available_missing_offline_and_timeout() {
        assert!(!WSL_SYSTEMD_PROBE_SCRIPT.contains("$("));
        assert_eq!(
            parse_systemd_scope_probe(Some("running")),
            WslSystemdScope::Available
        );
        assert_eq!(
            parse_systemd_scope_probe(Some("degraded\n")),
            WslSystemdScope::Available
        );
        assert_eq!(
            parse_systemd_scope_probe(Some("ccpanes-no-systemd")),
            WslSystemdScope::NoSystemd
        );
        assert_eq!(
            parse_systemd_scope_probe(Some("offline\nccpanes-offline")),
            WslSystemdScope::NoUserManager
        );
        assert_eq!(
            parse_systemd_scope_probe(Some("ccpanes-offline")),
            WslSystemdScope::NoUserManager
        );
        assert_eq!(
            parse_systemd_scope_probe(Some("")),
            WslSystemdScope::NoUserManager
        );
        assert!(matches!(
            parse_systemd_scope_probe(None),
            WslSystemdScope::Error(_)
        ));
        assert!(WslSystemdScope::NoSystemd
            .degraded_reason()
            .starts_with("no systemd user manager"));
    }

    /// argv 三态：关 → 无前缀；可用 → systemd-run；不可用 → nice + Degraded。
    #[test]
    fn wsl_scope_plan_three_states_only_prefix_argv() {
        let off = plan_wsl_scope(
            false,
            Some(&WslSystemdScope::Available),
            "1a2b3c4d-x",
            20,
            25,
        );
        assert!(off.prefix.is_empty());
        assert!(off.outcome.is_none());

        let on = plan_wsl_scope(
            true,
            Some(&WslSystemdScope::Available),
            "1a2b3c4d-x",
            20,
            25,
        );
        assert_eq!(
            on.prefix,
            vec![
                "systemd-run",
                "--user",
                "--scope",
                "-q",
                "--unit=ccpanes-1a2b3c4d",
                "-p",
                "CPUWeight=20",
                "-p",
                "MemoryHigh=25%",
                "--",
            ]
        );
        assert_eq!(on.outcome, Some(crate::models::PolicyOutcome::Applied));
        assert_eq!(
            on.applied_summary.as_deref(),
            Some("CPUWeight=20, MemoryHigh=25%")
        );

        // 默认 0 = 不设 MemoryHigh：argv 里没有它，摘要只报 CPUWeight。
        let default_memory = plan_wsl_scope(true, Some(&WslSystemdScope::Available), "s", 20, 0);
        assert_eq!(
            default_memory.prefix,
            vec![
                "systemd-run",
                "--user",
                "--scope",
                "-q",
                "--unit=ccpanes-s",
                "-p",
                "CPUWeight=20",
                "--",
            ]
        );
        assert_eq!(
            default_memory.applied_summary.as_deref(),
            Some("CPUWeight=20")
        );

        let degraded = plan_wsl_scope(true, Some(&WslSystemdScope::NoUserManager), "s", 20, 25);
        assert_eq!(degraded.prefix, vec!["nice", "-n", "10"]);
        assert!(degraded.applied_summary.is_none());
        match degraded.outcome {
            Some(crate::models::PolicyOutcome::Degraded { reason }) => {
                assert!(reason.starts_with("no systemd user manager"), "{reason}")
            }
            other => panic!("expected degraded, got {other:?}"),
        }
        // 探测缺席（None）按不可用处理，绝不默认 systemd-run。
        let unknown = plan_wsl_scope(true, None, "s", 0, 500);
        assert_eq!(unknown.prefix[0], "nice");
        // 越界参数钳位而不是拒绝。
        let clamped = plan_wsl_scope(true, Some(&WslSystemdScope::Available), "s", 0, 500);
        assert!(clamped.prefix.contains(&"CPUWeight=1".to_string()));
        assert!(clamped.prefix.contains(&"MemoryHigh=90%".to_string()));
    }

    /// 负结果 60 s 后重探，正结果 10 min 内复用。
    #[test]
    fn scope_probe_cache_negative_ttl_is_short_and_positive_ttl_is_long() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let cache = WslScopeProbeCache::new();
        let calls = AtomicUsize::new(0);
        let t0 = std::time::Instant::now();
        let probe_offline = || {
            calls.fetch_add(1, Ordering::SeqCst);
            WslSystemdScope::NoUserManager
        };
        assert_eq!(
            cache.get_or_probe_at("Ubuntu", t0, probe_offline),
            WslSystemdScope::NoUserManager
        );
        // 59 s：仍在负 TTL 内，不重探
        cache.get_or_probe_at(
            "Ubuntu",
            t0 + std::time::Duration::from_secs(59),
            probe_offline,
        );
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        // 刚过负 TTL：重探，这次可用
        let after_neg = t0 + WSL_SCOPE_PROBE_NEGATIVE_TTL;
        let probe_ok = || {
            calls.fetch_add(1, Ordering::SeqCst);
            WslSystemdScope::Available
        };
        assert_eq!(
            cache.get_or_probe_at("Ubuntu", after_neg, probe_ok),
            WslSystemdScope::Available
        );
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        // 正 TTL 内（9 min）复用；别的发行版各自缓存
        cache.get_or_probe_at(
            "Ubuntu",
            after_neg + std::time::Duration::from_secs(540),
            probe_ok,
        );
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        cache.get_or_probe_at("Debian", after_neg, probe_ok);
        assert_eq!(calls.load(Ordering::SeqCst), 3);
        // 过了正 TTL 重探
        cache.get_or_probe_at("Ubuntu", after_neg + WSL_SCOPE_PROBE_POSITIVE_TTL, probe_ok);
        assert_eq!(calls.load(Ordering::SeqCst), 4);
    }

    #[test]
    fn probe_cache_hit_skips_second_probe() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let cache = WslHostProbeCache::new();
        let calls = AtomicUsize::new(0);
        let ttl = std::time::Duration::from_secs(60);

        let first = cache.get_or_probe("Ubuntu", 8080, ttl, || {
            calls.fetch_add(1, Ordering::SeqCst);
            Some("172.20.0.1".to_string())
        });
        let second = cache.get_or_probe("Ubuntu", 8080, ttl, || {
            calls.fetch_add(1, Ordering::SeqCst);
            Some("should-not-run".to_string())
        });

        assert_eq!(first.as_deref(), Some("172.20.0.1"));
        assert_eq!(second.as_deref(), Some("172.20.0.1"));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn probe_cache_does_not_cache_failure() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let cache = WslHostProbeCache::new();
        let calls = AtomicUsize::new(0);
        let ttl = std::time::Duration::from_secs(60);

        let first = cache.get_or_probe("Ubuntu", 8080, ttl, || {
            calls.fetch_add(1, Ordering::SeqCst);
            None
        });
        let second = cache.get_or_probe("Ubuntu", 8080, ttl, || {
            calls.fetch_add(1, Ordering::SeqCst);
            Some("172.20.0.1".to_string())
        });

        assert_eq!(first, None);
        assert_eq!(second.as_deref(), Some("172.20.0.1"));
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn probe_cache_expires_after_ttl_and_keys_by_distro_port() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let cache = WslHostProbeCache::new();
        let calls = AtomicUsize::new(0);

        // TTL 为零：写入即过期，下一次必须重探
        let zero_ttl = std::time::Duration::ZERO;
        cache.get_or_probe("Ubuntu", 8080, zero_ttl, || {
            calls.fetch_add(1, Ordering::SeqCst);
            Some("a".to_string())
        });
        cache.get_or_probe("Ubuntu", 8080, zero_ttl, || {
            calls.fetch_add(1, Ordering::SeqCst);
            Some("b".to_string())
        });
        assert_eq!(calls.load(Ordering::SeqCst), 2);

        // 不同 port 是不同 key
        let ttl = std::time::Duration::from_secs(60);
        cache.get_or_probe("Ubuntu", 9090, ttl, || {
            calls.fetch_add(1, Ordering::SeqCst);
            Some("c".to_string())
        });
        assert_eq!(calls.load(Ordering::SeqCst), 3);
    }

    #[test]
    fn wsl_host_probe_script_covers_loopback_gateway_and_nameserver() {
        let script = wsl_host_probe_script();
        // 候选顺序：回环（mirrored）→ 默认网关（NAT）→ resolv.conf nameserver。
        assert!(script.contains("127.0.0.1"));
        assert!(script.contains("ip route show default"));
        assert!(script.contains("/etc/resolv.conf"));
        // 校验的是本 orchestrator 独有的 /api/health 载荷，非裸 TCP。
        assert!(script.contains("/api/health"));
        assert!(script.contains(r#""status""#));
        // 逐候选带 1s 超时兜底，避免黑洞候选阻塞。
        assert!(script.contains("timeout 1"));
    }

    #[cfg(windows)]
    #[test]
    fn wsl_host_probe_bash_arg_base64_round_trips_to_script() {
        use base64::Engine as _;
        let arg = wsl_host_probe_bash_arg(61012);
        assert!(arg.ends_with("| base64 -d | bash -s 61012"));
        let encoded = arg
            .strip_prefix("echo ")
            .and_then(|rest| rest.split_once(' ').map(|(b64, _)| b64))
            .expect("base64 blob");
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(encoded)
            .expect("valid base64");
        assert_eq!(
            String::from_utf8(decoded).expect("utf8"),
            wsl_host_probe_script()
        );
        // 命令参数只含 base64 安全字符 + 管道/空格，无引号 → 不受 wsl.exe 引号解析影响。
        assert!(!arg.contains('\'') && !arg.contains('"'));
    }

    #[test]
    fn append_codex_resume_args_keeps_prompt_after_resume_id() {
        let mut args = vec!["-C".to_string(), "/workspace/project".to_string()];

        append_codex_resume_args(
            &mut args,
            Some("session-123"),
            Some("continue fixing tests"),
        );

        assert_eq!(
            args,
            vec![
                "-C",
                "/workspace/project",
                "resume",
                "session-123",
                "continue fixing tests",
            ]
        );
    }

    #[test]
    fn append_codex_resume_args_keeps_prompt_without_resume_id() {
        let mut args = vec![];

        append_codex_resume_args(&mut args, None, Some("open the task"));

        assert_eq!(args, vec!["open the task"]);
    }

    #[test]
    fn codex_developer_instructions_arg_precedes_resume_and_prompt() {
        let mut args = vec!["-C".to_string(), "/workspace/project".to_string()];

        push_codex_developer_instructions_arg(&mut args, Some("profile skill"));
        append_codex_resume_args(&mut args, Some("session-123"), Some("continue"));

        assert_eq!(
            args,
            vec![
                "-C",
                "/workspace/project",
                "-c",
                "developer_instructions=\"profile skill\"",
                "resume",
                "session-123",
                "continue",
            ]
        );
    }

    #[test]
    fn codex_yolo_arg_precedes_resume_and_prompt() {
        let mut args = vec!["-C".to_string(), "/workspace/project".to_string()];

        push_codex_yolo_mode_arg(&mut args);
        append_codex_resume_args(&mut args, Some("session-123"), Some("continue"));

        assert_eq!(
            args,
            vec![
                "-C",
                "/workspace/project",
                "--dangerously-bypass-approvals-and-sandbox",
                "resume",
                "session-123",
                "continue",
            ]
        );
    }

    #[test]
    fn codex_mcp_isolation_prelude_no_longer_isolates_home_and_disables_unlisted() {
        let mut commands = Vec::new();

        push_wsl_codex_mcp_isolation_prelude(&mut commands, true, &["allowedserver".to_string()]);
        let script = render_wsl_launch_script(&commands);

        // 去隔离：不再 export 隔离 CODEX_HOME、不再 rm -rf、不再 sanitize 拷 config。
        assert!(!script.contains("export CODEX_HOME=\"$HOME/.cache/cc-panes/codex-home"));
        assert!(!script.contains("rm -rf \"$CODEX_HOME\""));
        assert!(!script.contains("(mcp_servers|plugins|marketplaces)"));
        // 改为：初始化禁用变量 + 枚举真实 config 对非 allowed server 追加 -c enabled=false。
        assert!(script.contains("CCPANES_CODEX_MCP_DISABLE=\"\""));
        assert!(script.contains("CCPANES_CODEX_REAL_HOME=\"${CODEX_HOME:-$HOME/.codex}\""));
        assert!(script.contains("mcp_servers.$CCPANES_MCP_NAME.enabled=false"));
        // allowed 名单写入 shell（含传入的 allowedserver + 隐式 ccpanes）。
        assert!(script.contains("allowedserver"));
        assert!(script.contains("ccpanes"));
    }

    #[test]
    fn codex_mcp_isolation_prelude_disabled_only_inits_empty_var() {
        let mut commands = Vec::new();
        push_wsl_codex_mcp_isolation_prelude(&mut commands, false, &[]);
        let script = render_wsl_launch_script(&commands);
        // 未开隔离：只初始化空变量，不枚举、不禁用。
        assert!(script.contains("CCPANES_CODEX_MCP_DISABLE=\"\""));
        assert!(!script.contains("mcp_servers.$CCPANES_MCP_NAME.enabled=false"));
    }

    #[test]
    fn render_wsl_launch_script_keeps_each_command_on_its_own_line() {
        let script = render_wsl_launch_script(&[
            "export TOKEN='secret'".to_string(),
            "exec codex '-C' '/mnt/d/repo'".to_string(),
        ]);

        assert!(script.contains("umask 077"));
        assert!(script.contains("chmod 600 \"$0\""));

        assert_eq!(
            script,
            "#!/usr/bin/env bash\nset -e\numask 077\nchmod 600 \"$0\" 2>/dev/null || true\ncase \"${LC_ALL:-${LANG:-}}\" in *[Uu][Tt][Ff]-8|*[Uu][Tt][Ff]8) ;; *) export LC_ALL=C.UTF-8 LANG=C.UTF-8 ;; esac\nexport TOKEN='secret'\nexec codex '-C' '/mnt/d/repo'\n"
        );
    }

    #[test]
    #[cfg(windows)]
    fn collect_wsl_codex_source_dirs_filters_to_bundled_dirs() {
        let root = unique_temp_dir("codex-source");
        fs::write(root.join(VERSION_FILE_NAME), "1.0.0").unwrap();
        fs::create_dir_all(root.join("ccpanes-launch-task")).unwrap();
        fs::write(root.join("ccpanes-launch-task").join("SKILL.md"), "body").unwrap();
        fs::create_dir_all(root.join("user-skill")).unwrap();
        fs::write(root.join("user-skill").join("SKILL.md"), "body").unwrap();

        let dirs = collect_wsl_codex_source_dirs(&root).unwrap();
        assert_eq!(dirs, vec!["ccpanes-launch-task"]);
        remove_dir(&root);
    }

    #[test]
    #[cfg(windows)]
    fn collect_wsl_pi_source_dirs_filters_to_bundled_dirs() {
        let root = unique_temp_dir("pi-source");
        fs::write(root.join(VERSION_FILE_NAME), "1.0.0").unwrap();
        fs::create_dir_all(root.join("ccpanes-launch-task")).unwrap();
        fs::write(root.join("ccpanes-launch-task").join("SKILL.md"), "body").unwrap();
        fs::create_dir_all(root.join("user-skill")).unwrap();
        fs::write(root.join("user-skill").join("SKILL.md"), "body").unwrap();

        let dirs = collect_wsl_pi_source_dirs(&root).unwrap();
        assert_eq!(dirs, vec!["ccpanes-launch-task"]);
        remove_dir(&root);
    }

    /// docs/110 批 4：Codex 内置 skill 在 WSL 里改为符号链接，不再拷贝。
    #[test]
    fn build_wsl_codex_skill_link_prelude_links_instead_of_copying() {
        let commands = super::build_wsl_codex_skill_link_prelude(
            "/mnt/c/Users/test/.cc-panes/skills/builtin/managed",
            &[String::from("ccpanes-launch-task")],
        );
        let script = commands.join("\n");
        assert!(script.contains("${CODEX_HOME:-$HOME/.codex}/skills"));
        assert!(script.contains(
            "ln -s \"$CCPANES_WSL_CODEX_SRC\"/'ccpanes-launch-task' \"$CCPANES_WSL_CODEX_LINK\""
        ));
        assert!(!script.contains("cp "), "no copies any more:\n{script}");
        assert!(!script.contains("find "));
        // 用户同名真实目录（不在清单里）不动：只在链接 / 不存在 / 我们的旧拷贝时重建
        assert!(script.contains("if [ -L \"$CCPANES_WSL_CODEX_LINK\" ] || [ ! -e \"$CCPANES_WSL_CODEX_LINK\" ] || [ \"$CCPANES_WSL_CODEX_OURS\" = 1 ]"));
        // 旧拷贝留下的版本戳删掉，清单写回
        assert!(script.contains("rm -f -- \"$CCPANES_WSL_CODEX_DST\"/"));
        assert!(script.contains(
            "printf '%s' \"$CCPANES_WSL_CODEX_EXPECTED\" > \"$CCPANES_WSL_CODEX_MANAGED_LIST\""
        ));
    }

    /// W8：门控 skill 关掉后要从 WSL 侧消失——只删「上次清单里有、本次期望集里没有」且带
    /// ccpanes- 前缀的条目。
    #[test]
    fn build_wsl_codex_skill_link_prelude_removes_only_previously_managed_dirs() {
        let commands = super::build_wsl_codex_skill_link_prelude(
            "/mnt/c/src",
            &[
                String::from("ccpanes-heavy-run"),
                String::from("ccpanes-launch-task"),
            ],
        );
        let script = commands.join("\n");
        assert!(
            script.contains("CCPANES_WSL_CODEX_EXPECTED='ccpanes-heavy-run ccpanes-launch-task'")
        );
        assert!(script.contains(".ccpanes-managed-skills"));
        let remove_line = commands
            .iter()
            .find(|line| line.starts_with("for ccpanes_dir"))
            .expect("delete branch");
        assert!(remove_line.contains("$CCPANES_WSL_CODEX_PREVIOUS"));
        assert!(remove_line.contains("case \"$ccpanes_dir\" in ccpanes-*)"));
        assert!(remove_line.contains("*\" $ccpanes_dir \"*) ;;"));
    }

    /// 生成的前置块在真 shell 里跑一遍：旧拷贝换成链接、用户自建目录不动、关掉的 skill 消失。
    #[cfg(unix)]
    #[test]
    fn build_wsl_codex_skill_link_prelude_runs_in_a_real_shell() {
        let root = tempfile::tempdir().unwrap();
        let src = root.path().join("src");
        let home = root.path().join("codex");
        let dst = home.join("skills");
        for name in ["ccpanes-a", "ccpanes-b"] {
            fs::create_dir_all(src.join(name)).unwrap();
            fs::write(src.join(name).join("SKILL.md"), name).unwrap();
        }
        // 上次的拷贝：ccpanes-a（仍期望）、ccpanes-old（已关掉）；用户自建 ccpanes-b 真实目录
        for name in ["ccpanes-a", "ccpanes-old", "ccpanes-b"] {
            fs::create_dir_all(dst.join(name)).unwrap();
            fs::write(dst.join(name).join("SKILL.md"), "stale").unwrap();
        }
        fs::write(dst.join(".ccpanes-managed-skills"), "ccpanes-a ccpanes-old").unwrap();
        fs::write(dst.join(VERSION_FILE_NAME_FOR_TEST), "1").unwrap();
        let commands = super::build_wsl_codex_skill_link_prelude(
            &src.to_string_lossy(),
            &[String::from("ccpanes-a"), String::from("ccpanes-b")],
        );
        let status = std::process::Command::new("bash")
            .arg("-c")
            .arg(commands.join("\n"))
            .env("CODEX_HOME", &home)
            .status()
            .unwrap();
        assert!(status.success());
        assert!(fs::symlink_metadata(dst.join("ccpanes-a"))
            .unwrap()
            .file_type()
            .is_symlink());
        assert_eq!(
            fs::read_to_string(dst.join("ccpanes-a").join("SKILL.md")).unwrap(),
            "ccpanes-a"
        );
        assert!(!dst.join("ccpanes-old").exists());
        // 用户的真实目录不在清单里：不动
        assert!(!fs::symlink_metadata(dst.join("ccpanes-b"))
            .unwrap()
            .file_type()
            .is_symlink());
        assert!(!dst.join(VERSION_FILE_NAME_FOR_TEST).exists());
        assert_eq!(
            fs::read_to_string(dst.join(".ccpanes-managed-skills")).unwrap(),
            "ccpanes-a ccpanes-b"
        );
        // 再跑一次是幂等的
        let status = std::process::Command::new("bash")
            .arg("-c")
            .arg(commands.join("\n"))
            .env("CODEX_HOME", &home)
            .status()
            .unwrap();
        assert!(status.success());
        assert!(fs::symlink_metadata(dst.join("ccpanes-a"))
            .unwrap()
            .file_type()
            .is_symlink());
    }

    #[cfg(unix)]
    const VERSION_FILE_NAME_FOR_TEST: &str =
        crate::services::default_skill_service::VERSION_FILE_NAME;

    #[test]
    #[cfg(windows)]
    fn build_wsl_pi_skill_sync_prelude_targets_effective_pi_root_without_recursive_cleanup() {
        let commands = build_wsl_pi_skill_sync_prelude(
            "/mnt/c/Users/test/.pi/agent/skills",
            &[String::from("ccpanes-launch-task")],
            cc_cli_adapters::PI_AGENT_HOME_DIR,
        );

        assert!(commands
            .iter()
            .any(|line: &String| line.contains("${PI_CODING_AGENT_DIR:-$HOME/.pi/agent}")));
        assert!(commands
            .iter()
            .any(|line: &String| line.contains("CCPANES_WSL_PI_ROOT#~/")));
        assert!(!commands
            .iter()
            .any(|line: &String| line.contains("find \"$CCPANES_WSL_PI_DST\"")));
        assert!(commands
            .iter()
            .any(|line: &String| line
                .contains("mkdir -p \"$CCPANES_WSL_PI_DST/ccpanes-launch-task\"")));
        assert!(commands.iter().any(|line: &String| line
            .contains("cp \"$CCPANES_WSL_PI_SRC/ccpanes-launch-task/SKILL.md\"")));
        assert!(commands.iter().any(|line: &String| line
            .contains("cp \"$CCPANES_WSL_PI_SRC/$CCPANES_WSL_DEFAULT_SKILLS_VERSION_FILE\"")));
    }

    #[test]
    #[cfg(windows)]
    fn managed_pi_wsl_state_uses_stable_session_root_and_safe_cleanup_target() {
        let mut env = HashMap::new();
        configure_managed_pi_wsl_state(
            &mut env,
            "session/with unsafe components",
            cc_cli_adapters::PI_MANAGED_STATE_DIR_NAME,
            cc_cli_adapters::PI_AGENT_HOME_DIR,
        );

        assert_eq!(
            env.get(cc_cli_adapters::PI_CODING_AGENT_SESSION_DIR_ENV)
                .map(String::as_str),
            Some("~/.pi/agent/sessions/ccpanes-managed")
        );
        let state_dir = env
            .get(cc_cli_adapters::PI_CODING_AGENT_DIR_ENV)
            .expect("managed Pi agent root");
        assert!(state_dir.starts_with("~/.cc-panes/pi-managed/runs/session-"));

        let cleanup = build_wsl_managed_pi_cleanup_prelude(
            "session/with unsafe components",
            cc_cli_adapters::PI_MANAGED_STATE_DIR_NAME,
        );
        let script = render_wsl_launch_script(&cleanup);
        assert!(script.contains("trap 'CCPANES_WSL_PI_EXIT=$?"));
        assert!(script.contains("rm -rf -- \"$CCPANES_WSL_PI_MANAGED_ROOT\""));
        assert!(script.contains("[ ! -L \"$HOME/.cc-panes\" ]"));
        assert!(!script.contains("session/with unsafe components"));
    }

    #[test]
    #[cfg(windows)]
    fn managed_omp_wsl_state_targets_omp_roots_exclusively() {
        let mut env = HashMap::new();
        configure_managed_pi_wsl_state(
            &mut env,
            "omp-wsl-state",
            cc_cli_adapters::OMP_MANAGED_STATE_DIR_NAME,
            cc_cli_adapters::OMP_AGENT_HOME_DIR,
        );

        let state_dir = env
            .get(cc_cli_adapters::PI_CODING_AGENT_DIR_ENV)
            .expect("managed omp agent root");
        assert!(state_dir.starts_with("~/.cc-panes/omp-managed/runs/session-"));
        assert!(!state_dir.contains("pi-managed"));
        assert_eq!(
            env.get(cc_cli_adapters::PI_CODING_AGENT_SESSION_DIR_ENV)
                .map(String::as_str),
            Some("~/.omp/agent/sessions/ccpanes-managed")
        );

        let prelude = build_wsl_managed_pi_cleanup_prelude(
            "omp-wsl-state",
            cc_cli_adapters::OMP_MANAGED_STATE_DIR_NAME,
        );
        let script = render_wsl_launch_script(&prelude);
        assert!(script.contains("$HOME/.cc-panes/omp-managed/runs"));
        assert!(!script.contains("pi-managed"));
    }

    #[test]
    #[cfg(windows)]
    fn forced_wsl_pi_cleanup_uses_a_safe_stdin_script_descriptor() {
        let session_id = "session/with unsafe components";
        let state_key = cc_cli_adapters::pi_managed_state_key(session_id);
        let cleanup = WslManagedPiStateCleanup::new(
            &ResolvedWslLaunch {
                wsl_path: PathBuf::from(r"C:\Windows\System32\wsl.exe"),
                distro: "Ubuntu".to_string(),
                remote_path: "/workspace/project".to_string(),
                workspace_remote_path: None,
                launch_cwd: None,
                windows_host: None,
                scope_prefix: Vec::new(),
                scope_outcome: None,
                scope_summary: None,
            },
            session_id,
            cc_cli_adapters::PI_MANAGED_STATE_DIR_NAME,
        );
        let mut captured = None;

        let ran = cleanup.cleanup_with(|wsl_path, distro, script| {
            captured = Some((
                wsl_path.to_path_buf(),
                distro.to_string(),
                script.to_string(),
            ));
            true
        });

        assert!(ran);
        let (wsl_path, distro, script) = captured.expect("cleanup invocation");
        assert_eq!(wsl_path, PathBuf::from(r"C:\Windows\System32\wsl.exe"));
        assert_eq!(distro, "Ubuntu");
        assert!(script.contains("$HOME/.cc-panes/pi-managed/runs"));
        assert!(script.contains(&state_key));
        assert!(script.contains("rm -rf -- \"$CCPANES_WSL_PI_MANAGED_ROOT\""));
        assert!(script.contains("[ -L \"$HOME/.cc-panes\" ]"));
        assert!(!script.contains(session_id));
        assert!(build_wsl_managed_pi_cleanup_script(
            "session-../../outside",
            cc_cli_adapters::PI_MANAGED_STATE_DIR_NAME
        )
        .is_none());
    }

    /// WSL 脚本里的并行度导出：只有五个非路径键，`${K:-v}` 让登录 profile 的值优先；
    /// `RIPGREP_CONFIG_PATH` 只走 WSLENV `/p`，不进脚本。
    #[cfg(windows)]
    #[test]
    fn wsl_perf_env_exports_cover_portable_keys_only() {
        let plan = crate::utils::perf_env::plan_perf_env(
            &crate::models::settings::PerformanceSettings::default(),
            16,
            Some(std::path::PathBuf::from(r"C:\data\runtime\rgrc")),
        );
        let mut env_vars = HashMap::new();
        crate::utils::perf_env::apply_perf_env_with(&mut env_vars, &plan, |_| false);

        let mut remote_parts = Vec::new();
        push_wsl_perf_env_exports(&mut remote_parts, &env_vars);

        assert_eq!(remote_parts.len(), 5);
        assert!(
            remote_parts.contains(&"export CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS:-'8'}".to_string())
        );
        assert!(remote_parts.contains(&"export MAKEFLAGS=${MAKEFLAGS:-'-j8'}".to_string()));
        assert!(!remote_parts
            .iter()
            .any(|part| part.contains("RIPGREP_CONFIG_PATH")));

        let mut none = Vec::new();
        push_wsl_perf_env_exports(&mut none, &HashMap::new());
        assert!(none.is_empty());
    }
}
