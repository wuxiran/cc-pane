//! 每会话 `--mcp-config` 文件与 `~/.claude.json` 里用户 MCP 的读取、清理

use super::ClaudeAdapter;
use crate::CliAdapterContext;
use anyhow::{Context, Result};
use std::fs;
use std::path::{Path, PathBuf};
use tracing::{info, warn};

impl ClaudeAdapter {
    /// 生成 MCP 配置文件，返回路径
    /// 配置 CC-Panes 的 HTTP/stdio MCP 端点 + 用户全局 MCP 服务器
    pub(super) fn generate_mcp_config(&self, ctx: &CliAdapterContext) -> Option<String> {
        // 启动档关掉 ccpanes 时只写共享 + 工作空间层（docs/110 批 0），不再要求
        // orchestrator 在线。
        let wants_ccpanes = ctx.wants_ccpanes_mcp();
        let proxy = wants_ccpanes
            .then(|| crate::mcp_proxy_invocation(ctx))
            .flatten();
        let http_endpoint = if wants_ccpanes && proxy.is_none() {
            Some((ctx.orchestrator_port?, ctx.orchestrator_token.as_ref()?))
        } else {
            None
        };

        info!(
            "[claude] generate_mcp_config: mode={}, shared_mcp={} servers, session={}",
            if proxy.is_some() {
                "stdio-proxy"
            } else {
                "http"
            },
            ctx.shared_mcp_urls.len(),
            ctx.session_id
        );

        // NOTE: 不做 TCP 健康检查。generate_mcp_config 在 Orchestrator 进程内部调用
        // （create_session → build_command），此时 Orchestrator 必然在运行。
        // 之前的 200ms connect_timeout 在高并发启动时会误判失败，导致 --mcp-config
        // 不被添加到 args，使 Claude CLI 将后续 prompt 位置参数误解为 flag 值。

        // Per-session MCP 配置文件，避免并发写同一文件的竞态
        let file_name = format!("mcp-{}.json", ctx.session_id);
        let config_path = ctx.data_dir.join(&file_name);

        crate::mcp_config_lifecycle::collect_retired_configs(&ctx.data_dir, &file_name);

        let ccpanes_server = if !wants_ccpanes {
            None
        } else {
            Some(Self::ccpanes_server_entry(ctx, proxy, http_endpoint)?)
        };

        let mut mcp_servers = serde_json::Map::new();
        if !cfg!(test) {
            Self::cleanup_legacy_global_mcp_servers(ctx);
        }

        Self::merge_user_global_servers(ctx, &mut mcp_servers);
        Self::merge_workspace_servers(ctx, &mut mcp_servers);
        Self::merge_shared_servers(ctx, &mut mcp_servers);

        // ccpanes 服务器（最高优先级，覆盖同名）
        if let Some(ccpanes_server) = ccpanes_server {
            mcp_servers.insert("ccpanes".to_string(), ccpanes_server);
        } else if mcp_servers.is_empty() {
            return None;
        }

        Self::write_mcp_config(&config_path, &mcp_servers)
    }

    /// 远程工作空间：在平常那份配置（可能没有）上加远端工具。写不出来就报错，不降级启动。
    pub(super) fn generate_remote_mcp_config(
        &self,
        ctx: &CliAdapterContext,
        server: serde_json::Value,
    ) -> Result<String> {
        let base = (!ctx.skip_mcp)
            .then(|| self.generate_mcp_config(ctx))
            .flatten();
        let mut servers = match base {
            Some(path) => {
                let config: serde_json::Value = serde_json::from_str(&fs::read_to_string(path)?)?;
                config["mcpServers"]
                    .as_object()
                    .cloned()
                    .unwrap_or_default()
            }
            None => serde_json::Map::new(),
        };
        servers.insert(crate::remote_workspace::MCP_SERVER_NAME.to_string(), server);
        let path = ctx.data_dir.join(format!("mcp-{}.json", ctx.session_id));
        Self::write_mcp_config(&path, &servers)
            .context("Failed to create the remote workspace MCP configuration; launch cancelled")
    }

    /// ccpanes 服务器条目：stdio 代理优先，否则 HTTP 端点。
    fn ccpanes_server_entry(
        ctx: &CliAdapterContext,
        proxy: Option<crate::McpProxyInvocation>,
        http_endpoint: Option<(u16, &String)>,
    ) -> Option<serde_json::Value> {
        if let Some(proxy) = proxy {
            Some(serde_json::json!({
                "type": "stdio",
                "command": proxy.command,
                "args": proxy.args,
            }))
        } else {
            let (port, token) = http_endpoint?;
            // HTTP 灰度关闭路径保持原行为。launchId 继续传给 orchestrator，
            // token 同时走 header 与 query 以兼容旧 Claude Code。
            let mut mcp_url = format!("http://127.0.0.1:{}/mcp?token={}", port, token);
            if let Some(launch_id) = ctx.launch_id.as_deref() {
                mcp_url.push_str("&launchId=");
                mcp_url.push_str(launch_id);
            }
            Some(serde_json::json!({
                "type": "http",
                "url": mcp_url,
                "headers": {
                    "Authorization": format!("Bearer {}", token)
                }
            }))
        }
    }

    /// 用户全局 `mcpServers`，优先级最低。
    fn merge_user_global_servers(
        ctx: &CliAdapterContext,
        mcp_servers: &mut serde_json::Map<String, serde_json::Value>,
    ) {
        // 合并用户全局 MCP 配置（低优先级）
        // 跳过已在 shared_mcp_urls 中的 server（它们将以 HTTP 模式注入）。
        // 隔离（docs/110 批 3）：只合并启动档显式允许的名字——会话带 `--strict-mcp-config`，
        // 不在这份文件里的 server 一律不加载，所以这里就是用户 server 的唯一入口。
        if let Some(serde_json::Value::Object(user_servers)) = if cfg!(test) {
            None
        } else {
            Self::read_user_global_mcp_servers(ctx)
        } {
            let total = user_servers.len();
            let mut merged = 0;
            let mut skipped = 0;
            for (name, config) in user_servers {
                if Self::should_skip_user_global_mcp_server(&name, &config) {
                    skipped += 1;
                    info!("[claude] Skipping legacy or managed MCP '{}'", name);
                } else if ctx.shared_mcp_urls.contains_key(&name) {
                    skipped += 1;
                    info!("[claude] Skipping stdio '{}' (shared HTTP available)", name);
                } else if ctx.hub_covered_mcp_servers.contains(&name) {
                    skipped += 1;
                    info!("[claude] Skipping '{}' (served through ccpanes-hub)", name);
                } else if !Self::user_server_allowed(ctx, &name) {
                    skipped += 1;
                    info!(
                        "[claude] Skipping '{}' (not selected by the isolating launch profile)",
                        name
                    );
                } else {
                    mcp_servers.insert(name, config);
                    merged += 1;
                }
            }
            info!(
                "[claude] User global MCP: {} total, {} merged, {} skipped (shared)",
                total, merged, skipped
            );
        }
    }

    /// 工作空间层 + 项目覆盖层的 server。
    fn merge_workspace_servers(
        ctx: &CliAdapterContext,
        mcp_servers: &mut serde_json::Map<String, serde_json::Value>,
    ) {
        // 工作空间层 + 项目覆盖层（docs/98）：覆盖用户全局同名，低于 shared / ccpanes
        let mut workspace_injected = 0usize;
        for (name, config) in ctx.allowed_workspace_mcp_servers() {
            // hub 覆盖的同名服务器以 hub 为准（与「共享版覆盖工作空间同名」同口径）
            if name == "ccpanes" || ctx.hub_covered_mcp_servers.contains(name) {
                continue;
            }
            mcp_servers.insert(name.clone(), config.clone());
            workspace_injected += 1;
        }
        if workspace_injected > 0 {
            info!(
                "[claude] Injected {} workspace/project MCP servers",
                workspace_injected
            );
        }
    }

    /// 共享 MCP Server。
    fn merge_shared_servers(
        ctx: &CliAdapterContext,
        mcp_servers: &mut serde_json::Map<String, serde_json::Value>,
    ) {
        // 注入共享 MCP Server（HTTP 模式）
        for (name, url) in &ctx.shared_mcp_urls {
            if let Some(remote) = ctx.shared_mcp_remote.get(name) {
                let mut entry = serde_json::json!({ "type": remote.transport, "url": url });
                if !remote.headers.is_empty() {
                    entry["headers"] = serde_json::json!(remote.headers);
                }
                mcp_servers.insert(name.clone(), entry);
                continue;
            }
            let shared_server = serde_json::json!({
                "type": "http",
                "url": url
            });
            mcp_servers.insert(name.clone(), shared_server);
        }
        if !ctx.shared_mcp_urls.is_empty() {
            info!(
                "[claude] Injected {} shared MCP servers (HTTP)",
                ctx.shared_mcp_urls.len()
            );
        }
    }

    /// 写出配置文件，返回它的路径；失败只记日志。
    fn write_mcp_config(
        config_path: &Path,
        mcp_servers: &serde_json::Map<String, serde_json::Value>,
    ) -> Option<String> {
        let config = serde_json::json!({ "mcpServers": mcp_servers });

        if let Err(error) = crate::mcp_config_lifecycle::prepare_config(config_path) {
            tracing::error!(%error, "Failed to prepare Claude MCP config");
            return None;
        }
        match std::fs::write(
            config_path,
            serde_json::to_string_pretty(&config).unwrap_or_default(),
        ) {
            Ok(_) => {
                info!(
                    "[claude] MCP config written to {} ({} servers)",
                    config_path.display(),
                    mcp_servers.len()
                );
                Some(config_path.to_string_lossy().into_owned())
            }
            Err(e) => {
                tracing::error!("[claude] Failed to write MCP config: {}", e);
                None
            }
        }
    }

    /// 隔离时只放行启动档允许的用户 server；不隔离时全部放行。
    fn user_server_allowed(ctx: &CliAdapterContext, name: &str) -> bool {
        !ctx.disable_unlisted_mcp_servers || ctx.allowed_mcp_server_ids.iter().any(|id| id == name)
    }

    /// 读取这次会话的全局状态文件里的 mcpServers
    fn read_user_global_mcp_servers(ctx: &CliAdapterContext) -> Option<serde_json::Value> {
        let path = Self::global_claude_config_path(ctx)?;
        Self::read_user_global_mcp_servers_at(&path)
    }

    /// Claude Code 的全局状态文件：默认是 `~/.claude.json`；会话用了登录账号
    /// （`CLAUDE_CONFIG_DIR` 指向账号目录）时，Claude 读写的是 `<账号目录>/.claude.json`。
    fn global_claude_config_path(ctx: &CliAdapterContext) -> Option<PathBuf> {
        Self::global_claude_config_path_for(ctx.login_account_dir(), dirs::home_dir())
    }

    pub(super) fn global_claude_config_path_for(
        account_dir: Option<PathBuf>,
        home: Option<PathBuf>,
    ) -> Option<PathBuf> {
        account_dir.or(home).map(|dir| dir.join(".claude.json"))
    }

    fn read_user_global_mcp_servers_at(path: &Path) -> Option<serde_json::Value> {
        let content = std::fs::read_to_string(path).ok()?;
        let parsed: serde_json::Value = serde_json::from_str(&content).ok()?;
        parsed.get("mcpServers").cloned()
    }

    fn cleanup_legacy_global_mcp_servers(ctx: &CliAdapterContext) {
        let Some(path) = Self::global_claude_config_path(ctx) else {
            return;
        };
        match Self::cleanup_legacy_global_mcp_servers_at(&path) {
            Ok(true) => info!(
                config = %path.display(),
                "claude: removed legacy global ccpanes MCP entries"
            ),
            Ok(false) => {}
            Err(error) => warn!(
                config = %path.display(),
                error = %error,
                "claude: failed to clean legacy global ccpanes MCP entries"
            ),
        }
    }

    fn cleanup_legacy_global_mcp_servers_at(path: &Path) -> Result<bool> {
        if !path.exists() {
            return Ok(false);
        }
        let content = fs::read_to_string(path)?;
        let mut parsed: serde_json::Value = serde_json::from_str(&content)?;
        let Some(servers) = parsed
            .get_mut("mcpServers")
            .and_then(|value| value.as_object_mut())
        else {
            return Ok(false);
        };
        let original_len = servers.len();
        servers.retain(|name, config| !Self::is_legacy_global_ccpanes_mcp_server(name, config));
        if servers.len() == original_len {
            return Ok(false);
        }
        // ~/.claude.json 存有 Claude Code 全部全局状态（项目列表 / oauth / 历史）。
        // 改写前先备份，再走 temp+fsync+rename 原子写，杜绝崩溃/断电截断丢数据。
        let backup_path = {
            let mut name = path
                .file_name()
                .map(|name| name.to_os_string())
                .unwrap_or_else(|| std::ffi::OsString::from(".claude.json"));
            name.push(".ccpanes.bak");
            path.with_file_name(name)
        };
        fs::copy(path, &backup_path).with_context(|| {
            format!(
                "failed to back up Claude config to {}",
                backup_path.display()
            )
        })?;
        crate::fs_atomic::write_atomic(path, serde_json::to_string_pretty(&parsed)?)?;
        Ok(true)
    }

    fn should_skip_user_global_mcp_server(name: &str, config: &serde_json::Value) -> bool {
        name == "ccpanes" || Self::is_legacy_global_ccpanes_mcp_server(name, config)
    }

    fn is_legacy_global_ccpanes_mcp_server(name: &str, config: &serde_json::Value) -> bool {
        name == "ccpanes-fixed" || Self::mcp_command_references_ccpanes_proxy(config)
    }

    fn mcp_command_references_ccpanes_proxy(config: &serde_json::Value) -> bool {
        config
            .get("command")
            .and_then(|command| command.as_str())
            .map(|command| command.contains("ccpanes-proxy"))
            .unwrap_or(false)
    }
}

#[cfg(test)]
#[path = "mcp_config_tests.rs"]
mod tests;
