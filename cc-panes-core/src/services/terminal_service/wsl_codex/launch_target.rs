//! 一次 WSL 启动的目标：发行版、wsl.exe、工作目录与 argv 前缀。

#[cfg(windows)]
use super::super::cached_which;
use super::super::TerminalService;
#[cfg(windows)]
use super::paths::windows_path_to_wsl;
#[cfg(windows)]
use super::scope::{plan_wsl_scope, probe_wsl_systemd_scope};
use crate::models::WslLaunchInfo;
use anyhow::{anyhow, Result};
use std::collections::HashMap;
#[cfg(windows)]
use std::path::Path;
use std::path::PathBuf;
#[cfg(windows)]
use tracing::warn;

#[derive(Debug, Clone)]
pub(in super::super) struct ResolvedWslLaunch {
    pub(in super::super) wsl_path: PathBuf,
    pub(in super::super) distro: String,
    pub(in super::super) remote_path: String,
    pub(in super::super) workspace_remote_path: Option<String>,
    pub(in super::super) launch_cwd: Option<String>,
    pub(in super::super) windows_host: Option<String>,
    /// W6：`-- ` 之后、`bash` 之前的 argv 前缀（`systemd-run … --` / `nice -n 10` / 空）。
    pub(in super::super) scope_prefix: Vec<String>,
    /// W6：配额策略结果，spawn 后覆盖 `resource_policy` 状态；`None` = 开关关着。
    pub(in super::super) scope_outcome: Option<crate::models::PolicyOutcome>,
    /// W6：Applied 时实际下发的配额摘要，进 `ResourcePolicyStatus.reason`。
    pub(in super::super) scope_summary: Option<String>,
}

impl ResolvedWslLaunch {
    pub(super) fn cli_cwd(&self) -> &str {
        self.launch_cwd
            .as_deref()
            .or(self.workspace_remote_path.as_deref())
            .unwrap_or(&self.remote_path)
    }

    pub(in super::super) fn project_cwd(&self) -> &str {
        self.launch_cwd.as_deref().unwrap_or(&self.remote_path)
    }

    /// The hook synchronizer writes through the Windows filesystem, while cwd
    /// is a Linux path. Use this distro's share, including native /home paths.
    pub(in super::super) fn launch_cwd_host_path(&self) -> Option<String> {
        self.launch_cwd
            .as_ref()
            .map(|cwd| format!(r"\\wsl.localhost\{}{}", self.distro, cwd.replace('/', r"\")))
    }
}

#[cfg(windows)]
pub(super) fn resolve_wsl_launch_cwd(path: &str, distro: &str) -> Result<String> {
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

/// 通用 WSL 启动参数输入：路径都是 guest 形式；工作空间与项目同目录时视为没有工作空间。
pub(super) fn wsl_launch_args_input<'a>(
    remote_path: &'a str,
    workspace_remote_path: Option<&'a str>,
    launch_dir: &'a str,
    adapter_options: &'a HashMap<String, serde_json::Value>,
) -> cc_cli_adapters::launch_args::LaunchArgsInput<'a> {
    use cc_cli_adapters::launch_args::{LaunchArgsInput, LaunchRuntime};
    LaunchArgsInput {
        workspace_path: workspace_remote_path.filter(|workspace| *workspace != remote_path),
        launch_dir,
        ..LaunchArgsInput::new(LaunchRuntime::Wsl, remote_path, adapter_options)
    }
}

pub(super) fn is_wsl_home_path(path: &str) -> bool {
    matches!(path.trim(), "~" | "~/")
}

impl TerminalService {
    #[cfg(windows)]
    pub(in super::super) fn resolve_wsl_launch(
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
    pub(in super::super) fn resolve_wsl_launch(
        &self,
        _wsl: &WslLaunchInfo,
        _session_id: &str,
    ) -> Result<ResolvedWslLaunch> {
        Err(anyhow!("WSL launch is only supported on Windows"))
    }

    /// Independent cwd override; project and workspace identities are not mutated.
    #[cfg(windows)]
    pub(in super::super) fn apply_wsl_launch_cwd(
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
    pub(in super::super) fn apply_wsl_launch_cwd(
        &self,
        _resolved: &mut ResolvedWslLaunch,
        _launch_cwd: &str,
    ) -> Result<()> {
        Err(anyhow!("WSL launch is only supported on Windows"))
    }
}
