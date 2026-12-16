//! 会话配额（W6）：探测发行版的 `systemd --user`，决定 argv 前缀。

use std::collections::HashMap;
#[cfg(windows)]
use std::path::Path;
#[cfg(windows)]
use tracing::info;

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
