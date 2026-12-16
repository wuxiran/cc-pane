//! 把 ccpanes / 共享 / 工作空间层 MCP 下发给 WSL 内的 CLI，以及每会话配置的回收。

use super::super::TerminalService;
use super::launch_target::ResolvedWslLaunch;
#[cfg(windows)]
use super::paths::windows_path_to_wsl;
use super::toml_format::format_toml_value_for_cli;
#[cfg(windows)]
use anyhow::anyhow;
use anyhow::Result;
use cc_panes_paths::posix_quote;
use std::collections::HashMap;
#[cfg(windows)]
use std::path::Path;
#[cfg(windows)]
use tracing::{info, warn};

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
        TerminalService::shell_escape(&url)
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

#[cfg(windows)]
pub(super) fn rewrite_local_mcp_url_for_wsl(url: &str, windows_host: &str) -> String {
    for prefix in ["http://127.0.0.1:", "http://localhost:", "http://[::1]:"] {
        if let Some(rest) = url.strip_prefix(prefix) {
            return format!("http://{}:{}", windows_host, rest);
        }
    }
    url.to_string()
}

/// 同一份 Claude MCP 配置的**两种形式**，一次算清避免两侧各拼各的：
/// - `.1` 宿主侧写文件用的 Windows 路径（`C:\Users\...\.cc-panes\wsl-claude-mcp-<id>.json`）
/// - `.2` 传给 WSL 内 CLI `--mcp-config` 的路径（`/mnt/c/Users/.../wsl-claude-mcp-<id>.json`）
///
/// 这两个**不是同一个字符串**：把 Windows 形式交给 WSL 内进程会当成相对路径，
/// 把 `/mnt/...` 形式交给 Windows 进程会被解析成 `D:\mnt\c\...`（盘符相对）。
/// `.0` 是文件名，供同目录的残留清扫比对。
#[cfg(windows)]
pub(super) fn wsl_claude_mcp_config_paths(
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
pub(in super::super) fn cleanup_session_mcp_configs(data_dir: &std::path::Path, session_id: &str) {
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
pub(super) fn push_wsl_codex_mcp_isolation_prelude(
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
        posix_quote(&allowed_lines)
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

impl TerminalService {
    #[cfg(windows)]
    pub(in super::super) fn ensure_wsl_codex_mcp_registered(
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
    pub(in super::super) fn ensure_wsl_codex_mcp_registered(
        &self,
        _session_id: &str,
        _wsl: &ResolvedWslLaunch,
        _env_vars: &HashMap<String, String>,
        _skip_mcp: bool,
    ) -> Result<()> {
        Ok(())
    }

    #[cfg(windows)]
    pub(super) fn write_wsl_claude_mcp_config(
        &self,
        session_id: &str,
        wsl: &ResolvedWslLaunch,
        env_vars: &HashMap<String, String>,
        adapter_options: &HashMap<String, serde_json::Value>,
        shared_mcp_urls: &HashMap<String, String>,
        workspace_http_servers: &[(String, String)],
    ) -> Result<Option<String>> {
        let proxy = super::super::wsl_mcp_proxy::invocation(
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
        let mut servers =
            Self::wsl_claude_http_servers(wsl, shared_mcp_urls, workspace_http_servers);
        servers.insert("ccpanes".to_string(), ccpanes);
        let config = serde_json::json!({ "mcpServers": servers });

        cc_cli_adapters::mcp_config_lifecycle::prepare_config(&config_path)?;
        std::fs::write(&config_path, serde_json::to_string_pretty(&config)?)?;

        Ok(Some(wsl_config_path))
    }

    /// 共享 MCP 与工作空间 / 项目层 HTTP MCP 的条目，回环地址换成 guest 能连到的宿主。
    #[cfg(windows)]
    fn wsl_claude_http_servers(
        wsl: &ResolvedWslLaunch,
        shared_mcp_urls: &HashMap<String, String>,
        workspace_http_servers: &[(String, String)],
    ) -> serde_json::Map<String, serde_json::Value> {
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
        servers
    }

    #[cfg(not(windows))]
    pub(super) fn write_wsl_claude_mcp_config(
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
}
