//! 拼装 WSL 内的 Codex 启动命令。

use super::super::TerminalService;
#[cfg(windows)]
use super::env::{
    push_wsl_ccpanes_env_exports, push_wsl_cli_color_env_exports, push_wsl_env_exports,
    push_wsl_perf_env_exports, push_wsl_provider_env_unsets,
};
use super::launch_target::ResolvedWslLaunch;
#[cfg(windows)]
use super::launch_target::{is_wsl_home_path, wsl_launch_args_input};
#[cfg(windows)]
use super::mcp_config::{
    push_codex_ccpanes_mcp_overrides, push_wsl_codex_mcp_isolation_prelude,
    rewrite_local_mcp_url_for_wsl,
};
#[cfg(windows)]
use super::native_cli::push_wsl_native_cli_resolution_prelude;
#[cfg(windows)]
use super::skill_sync::build_wsl_codex_workspace_skill_link_prelude;
#[cfg(windows)]
use super::toml_format::{format_toml_key_segment_for_cli, format_toml_value_for_cli};
use super::workspace_injection::WslWorkspaceInjection;
#[cfg(windows)]
use crate::models::CliTool;
#[cfg(windows)]
use anyhow::anyhow;
use anyhow::Result;
use std::collections::HashMap;
#[cfg(windows)]
use tracing::{info, warn};

/// 共享与工作空间 / 项目层 HTTP MCP 的 `-c` 覆盖。
#[cfg(windows)]
fn push_codex_http_servers(
    mcp_args: &mut Vec<String>,
    wsl: &ResolvedWslLaunch,
    shared_mcp_urls: &HashMap<String, String>,
    workspace_injection: &WslWorkspaceInjection,
) {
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
        mcp_args.push("-c".to_string());
        mcp_args.push(format!(
            "mcp_servers.{}.url={}",
            format_toml_key_segment_for_cli(name),
            format_toml_value_for_cli(&toml::Value::String(mcp_url))
        ));
    }
}

/// 日志脱敏：exec 行含 MCP token / developer_instructions / prompt
#[cfg(windows)]
fn masked_exec_log(
    remote_parts: &[String],
    append_system_prompt: Option<&str>,
    initial_prompt: Option<&str>,
) -> String {
    let mut text =
        cc_cli_adapters::mask_token_values(remote_parts.last().map(String::as_str).unwrap_or(""));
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
}

impl TerminalService {
    #[cfg(windows)]
    #[allow(clippy::too_many_arguments)]
    pub(in super::super) fn build_wsl_command(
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
        let adapter = self
            .cli_registry
            .get(CliTool::Codex.as_id())
            .ok_or_else(|| anyhow!("WSL launch: Codex adapter is not registered"))?;
        // 登录目录启动不传 `-C`
        let launch_dir = if is_wsl_home_path(wsl.project_cwd()) {
            ""
        } else {
            wsl.project_cwd()
        };
        let mut input = wsl_launch_args_input(&wsl.remote_path, None, launch_dir, adapter_options);
        input.provider = provider;
        input.yolo_mode = yolo_mode;
        input.append_system_prompt = append_system_prompt;
        input.initial_prompt = initial_prompt;

        if !skip_mcp {
            self.push_codex_ccpanes_args(
                &mut input.mcp_args,
                wsl,
                env_vars,
                adapter_options,
                yolo_mode,
            )?;

            push_codex_http_servers(
                &mut input.mcp_args,
                wsl,
                shared_mcp_urls,
                workspace_injection,
            );

            // 关闭用户全局未列出的 plugins（plugins 是 stable feature，默认开）。
            // marketplaces 非 config section、用户 config 通常无此段，无需处理。
            if disable_unlisted_mcp_servers {
                input.mcp_isolation_args.push("--disable".to_string());
                input.mcp_isolation_args.push("plugins".to_string());
            }
        } else {
            input.mcp_args.push("-c".to_string());
            input
                .mcp_args
                .push("mcp_servers.ccpanes.enabled=false".to_string());
        }

        input.resume_id = self.existing_codex_resume_id(wsl, session_id, resume_id);
        let launch =
            cc_cli_adapters::launch_args::build_launch_args(adapter.as_ref(), session_id, &input)?;
        let mut provider_env = provider_env.clone();
        provider_env.extend(launch.env);

        let mut remote_parts = Vec::new();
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
        self.push_codex_skill_links(&mut remote_parts, wsl, workspace_injection);

        // CC_PANES_API_TOKEN 不再以 `export` 写进落盘的启动脚本：terminal_service 已把它
        // 列进 WSLENV（与 CC_PANES_API_PORT / BASE_URL 一起）直接透传进 guest 进程环境，
        // hook 与 bearer_token_env_var 都从那里读。脚本里留一份等于把 token 写到 NTFS 上
        // （chmod 600 在 drvfs 无效）。

        let escaped_codex_args = launch
            .args
            .iter()
            .map(|arg| Self::shell_escape(arg))
            .collect::<Vec<_>>()
            .join(" ");
        // $CCPANES_CODEX_MCP_DISABLE 由 prelude 填充为「-c mcp_servers.X.enabled=false ...」，
        // 需未转义地展开（多个 token），且必须在 resume 子命令之前 → 紧跟 codex 之后。
        push_wsl_native_cli_resolution_prelude(&mut remote_parts, &adapter.info().executable);
        remote_parts.push(format!(
            "exec \"$CCPANES_CLI_BIN\" $CCPANES_CODEX_MCP_DISABLE {}",
            escaped_codex_args
        ));

        let final_exec_log = masked_exec_log(&remote_parts, append_system_prompt, initial_prompt);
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
    pub(in super::super) fn build_wsl_command(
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

    /// ccpanes MCP 的 `-c` 覆盖：有 stdio 代理走代理，否则走 HTTP + bearer 环境变量。
    #[cfg(windows)]
    fn push_codex_ccpanes_args(
        &self,
        mcp_args: &mut Vec<String>,
        wsl: &ResolvedWslLaunch,
        env_vars: &HashMap<String, String>,
        adapter_options: &HashMap<String, serde_json::Value>,
        yolo_mode: bool,
    ) -> Result<()> {
        let proxy = super::super::wsl_mcp_proxy::invocation(
            adapter_options,
            self.app_paths.data_dir(),
            env_vars.get("CC_PANES_LAUNCH_ID").map(String::as_str),
        )?;
        let mut ccpanes_configured = true;
        if let Some(proxy) = proxy.as_ref() {
            super::super::wsl_mcp_proxy::push_codex_overrides(mcp_args, proxy);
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
                mcp_args,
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
            mcp_args.push("-c".to_string());
            mcp_args.push(cc_cli_adapters::CCPANES_TOOLS_AUTO_APPROVE_OVERRIDE.to_string());
        }
        Ok(())
    }

    /// 目标会话确定不存在时丢弃 resume，改开新会话。
    #[cfg(windows)]
    fn existing_codex_resume_id<'a>(
        &self,
        wsl: &ResolvedWslLaunch,
        session_id: &str,
        resume_id: Option<&'a str>,
    ) -> Option<&'a str> {
        // resume 前预检：codex 会话库里若已无该 id 的 rollout 文件（被存错/从未落盘/v4 抓错），
        // 拿它去 `codex resume <id>` 会被 codex 拒绝并秒退 → pane 半残。此时回退为开新会话。
        // fail-open：仅在"确定不存在"时丢弃 resume；检查本身失败则保留，避免误伤。
        match resume_id {
            Some(id)
                if super::super::osc_resume_capture::codex_rollout_exists(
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
                    super::super::osc_resume_capture::emit_resume_downgrade_warning(
                        &emitter, session_id, id, "wsl",
                    );
                }
                None
            }
            other => other,
        }
    }

    /// 内置与工作空间 skill 的符号链接脚本；内置的准备失败只告警，不挡启动。
    #[cfg(windows)]
    fn push_codex_skill_links(
        &self,
        remote_parts: &mut Vec<String>,
        wsl: &ResolvedWslLaunch,
        workspace_injection: &WslWorkspaceInjection,
    ) {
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
    }
}
