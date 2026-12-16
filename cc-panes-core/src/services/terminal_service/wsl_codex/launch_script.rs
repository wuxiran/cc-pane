//! WSL 启动脚本的落盘与 wsl.exe 命令行拼装。

use super::super::TerminalService;
#[cfg(windows)]
use super::launch_target::is_wsl_home_path;
use super::launch_target::ResolvedWslLaunch;
#[cfg(windows)]
use super::paths::windows_path_to_wsl;
#[cfg(windows)]
use anyhow::anyhow;
use anyhow::Result;
#[cfg(windows)]
use std::path::Path;
#[cfg(windows)]
use tracing::info;

pub(super) const WSL_BASH_EVAL_FLAG: &str = "-lic";
#[cfg(windows)]
pub(super) const WSL_BASH_LOGIN_FLAG: &str = "-l";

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

pub(super) fn render_wsl_launch_script(commands: &[String]) -> String {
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
    pub(super) fn build_wsl_script_command(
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
    pub(in super::super) fn build_wsl_shell_command(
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
    pub(in super::super) fn build_wsl_shell_command(
        &self,
        _wsl: &ResolvedWslLaunch,
    ) -> Result<(String, Vec<String>)> {
        unreachable!("WSL launch is only supported on Windows")
    }
}
