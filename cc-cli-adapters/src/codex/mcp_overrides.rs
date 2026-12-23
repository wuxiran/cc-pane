//! MCP 注入与隔离的 `-c` 覆盖

use super::CodexAdapter;
use crate::CliAdapterContext;
use std::collections::{BTreeSet, HashSet};
use std::fs;
use std::path::Path;
use tracing::info;

impl CodexAdapter {
    fn push_mcp_url_override(args: &mut Vec<String>, name: &str, url: &str) {
        args.push("-c".to_string());
        args.push(format!(
            "mcp_servers.{}.url={}",
            Self::format_toml_key_segment_for_cli(name),
            Self::format_toml_string_for_cli(url)
        ));
    }

    fn push_mcp_stdio_override(
        args: &mut Vec<String>,
        name: &str,
        invocation: &crate::McpProxyInvocation,
    ) {
        let key = Self::format_toml_key_segment_for_cli(name);
        args.push("-c".to_string());
        args.push(format!(
            "mcp_servers.{key}.command={}",
            Self::format_toml_string_for_cli(&invocation.command)
        ));
        let values = invocation
            .args
            .iter()
            .cloned()
            .map(toml::Value::String)
            .collect();
        args.push("-c".to_string());
        args.push(format!(
            "mcp_servers.{key}.args={}",
            toml::Value::Array(values)
        ));
    }

    pub(super) fn push_mcp_enabled_override(args: &mut Vec<String>, name: &str, enabled: bool) {
        args.push("-c".to_string());
        args.push(format!(
            "mcp_servers.{}.enabled={}",
            Self::format_toml_key_segment_for_cli(name),
            enabled
        ));
    }

    fn push_ccpanes_enabled_tools_override(args: &mut Vec<String>) {
        args.push("-c".to_string());
        args.push(crate::ccpanes_enabled_tools_override());
    }

    fn push_ccpanes_auto_approve_override(args: &mut Vec<String>, yolo_mode: bool) {
        if yolo_mode {
            args.push("-c".to_string());
            args.push(crate::CCPANES_TOOLS_AUTO_APPROVE_OVERRIDE.to_string());
        }
    }

    pub(super) fn push_mcp_overrides(&self, args: &mut Vec<String>, ctx: &CliAdapterContext) {
        let proxy = ctx
            .wants_ccpanes_mcp()
            .then(|| crate::mcp_proxy_invocation(ctx))
            .flatten();
        Self::push_ccpanes_server_overrides(args, ctx, proxy.as_ref());
        let workspace_servers = Self::push_workspace_server_overrides(args, ctx);
        let workspace_injected = workspace_servers.len();
        Self::push_shared_server_overrides(args, ctx);
        Self::push_hub_covered_server_disables(args, ctx);
        if ctx.yolo_mode {
            Self::push_yolo_auto_approve_overrides(args, ctx, &workspace_servers);
        }

        info!(
            session_id = %ctx.session_id,
            shared_mcp = ctx.shared_mcp_urls.len(),
            workspace_mcp = workspace_injected,
            ccpanes_mode = if proxy.is_some() { "stdio-proxy" } else { "http" },
            "codex: MCP configured via per-launch CLI overrides"
        );
    }

    /// ccpanes 自身：关闭时显式禁用，否则 stdio 代理优先、其次 HTTP 端点。
    fn push_ccpanes_server_overrides(
        args: &mut Vec<String>,
        ctx: &CliAdapterContext,
        proxy: Option<&crate::McpProxyInvocation>,
    ) {
        if !ctx.wants_ccpanes_mcp() {
            // 启动档只关 ccpanes：显式禁用残留的全局 ccpanes 段，共享 / 工作空间层照常注入
            Self::push_mcp_enabled_override(args, "ccpanes", false);
        } else if let Some(invocation) = proxy {
            Self::push_mcp_stdio_override(args, "ccpanes", invocation);
            Self::push_mcp_enabled_override(args, "ccpanes", true);
            Self::push_ccpanes_enabled_tools_override(args);
            Self::push_ccpanes_auto_approve_override(args, ctx.yolo_mode);
        } else if let (Some(port), Some(token)) =
            (ctx.orchestrator_port, ctx.orchestrator_token.as_ref())
        {
            let mut url = format!("http://127.0.0.1:{}/mcp?token={}", port, token);
            if let Some(launch_id) = ctx.launch_id.as_deref() {
                url.push_str("&launchId=");
                url.push_str(launch_id);
            }
            // token 通过 url 的 ?token= 传（orchestrator 鉴权中间件认 query token）。
            // 不再注入 bearer_token_env_var：Codex 的 dotted -c 只覆盖 .url，覆盖不掉
            // 全局 config.toml 里旧的 .bearer_token_env_var，缺 CC_PANES_API_TOKEN 环境
            // 变量时会启动失败（见 docs/18）。去掉对环境变量的依赖。
            Self::push_mcp_url_override(args, "ccpanes", &url);
            Self::push_mcp_enabled_override(args, "ccpanes", true);
            Self::push_ccpanes_enabled_tools_override(args);
            Self::push_ccpanes_auto_approve_override(args, ctx.yolo_mode);
        }
    }

    /// 返回实际注入的工作空间 / 项目 server 名。
    fn push_workspace_server_overrides(
        args: &mut Vec<String>,
        ctx: &CliAdapterContext,
    ) -> Vec<String> {
        // 工作空间层 + 项目覆盖层（docs/98）先于 shared 写入：同名时 shared 的 URL 后写覆盖。
        let mut workspace_injected = Vec::new();
        for (name, config) in ctx.allowed_workspace_mcp_servers() {
            if name == "ccpanes"
                || ctx.shared_mcp_urls.contains_key(name)
                || ctx.hub_covered_mcp_servers.contains(name)
            {
                continue;
            }
            if Self::push_mcp_json_override(args, name, config) {
                workspace_injected.push(name.clone());
            }
        }
        workspace_injected
    }

    /// 共享 server 的 URL 与远程请求头。
    fn push_shared_server_overrides(args: &mut Vec<String>, ctx: &CliAdapterContext) {
        for (name, url) in &ctx.shared_mcp_urls {
            Self::push_mcp_url_override(args, name, url);
            if let Some(remote) = ctx.shared_mcp_remote.get(name) {
                if !remote.headers.is_empty() {
                    let headers = remote
                        .headers
                        .iter()
                        .map(|(key, value)| {
                            format!(
                                "{} = {}",
                                Self::format_toml_string_for_cli(key),
                                Self::format_toml_string_for_cli(value)
                            )
                        })
                        .collect::<Vec<_>>()
                        .join(", ");
                    args.push("-c".to_string());
                    args.push(format!(
                        "mcp_servers.{}.http_headers={{ {} }}",
                        Self::format_toml_key_segment_for_cli(name),
                        headers
                    ));
                }
            }
        }
    }

    /// YOLO 启动时，这次会话会加载的其他 MCP server 也免确认（issue #64 第 4 条）：
    /// `--dangerously-bypass-approvals-and-sandbox` 不管 MCP 工具确认框，worker 会停在
    /// 别家 server 的确认框上无人应答。ccpanes 自己在 [`Self::push_ccpanes_server_overrides`] 里处理。
    ///
    /// 只给确实有传输方式的 server 写：本次注入的工作空间 / 共享 server，以及用户 config.toml
    /// 里已有的段。对不存在的名字单写这一项会造出缺 command/url 的表，Codex 启动报错。
    /// 被 hub 接管而禁用、或被隔离禁用的不写。
    fn push_yolo_auto_approve_overrides(
        args: &mut Vec<String>,
        ctx: &CliAdapterContext,
        workspace_servers: &[String],
    ) {
        // 用包装命令启动时不知道它会把 CODEX_HOME 指到哪，宁可多一次确认框也不能让 Codex 起不来。
        let mut names = if launches_codex_directly(ctx) {
            Self::configured_mcp_server_names(ctx)
        } else {
            BTreeSet::new()
        };
        names.extend(workspace_servers.iter().cloned());
        names.extend(ctx.shared_mcp_urls.keys().cloned());
        names.remove("ccpanes");
        for name in names {
            let isolated =
                ctx.disable_unlisted_mcp_servers && !ctx.allowed_mcp_server_ids.contains(&name);
            if isolated || ctx.hub_covered_mcp_servers.contains(&name) {
                continue;
            }
            args.push("-c".to_string());
            args.push(format!(
                "mcp_servers.{}.default_tools_approval_mode=\"approve\"",
                Self::format_toml_key_segment_for_cli(&name)
            ));
        }
    }

    /// 禁用用户 config.toml 里已由 hub 代理的同名 server。
    fn push_hub_covered_server_disables(args: &mut Vec<String>, ctx: &CliAdapterContext) {
        if !ctx.hub_covered_mcp_servers.is_empty() {
            for name in Self::hub_covered_names_to_disable(
                &ctx.hub_covered_mcp_servers,
                &Self::configured_mcp_server_names(ctx),
            ) {
                Self::push_mcp_enabled_override(args, &name, false);
            }
        }
    }

    /// Expand one Claude-shaped `mcpServers` entry into `-c mcp_servers.<name>.*` overrides.
    /// Returns false (and pushes nothing) when the entry has neither a command nor a url.
    pub(crate) fn push_mcp_json_override(
        args: &mut Vec<String>,
        name: &str,
        config: &serde_json::Value,
    ) -> bool {
        let key = Self::format_toml_key_segment_for_cli(name);
        if let Some(url) = config.get("url").and_then(serde_json::Value::as_str) {
            if !url.trim().is_empty() {
                Self::push_mcp_url_override(args, name, url);
                Self::push_mcp_enabled_override(args, name, true);
                return true;
            }
        }
        let Some(command) = config
            .get("command")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
        else {
            return false;
        };
        args.push("-c".to_string());
        args.push(format!(
            "mcp_servers.{key}.command={}",
            Self::format_toml_string_for_cli(command)
        ));
        let arg_values = config
            .get("args")
            .and_then(serde_json::Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| item.as_str().map(|s| toml::Value::String(s.to_string())))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        args.push("-c".to_string());
        args.push(format!(
            "mcp_servers.{key}.args={}",
            toml::Value::Array(arg_values)
        ));
        if let Some(env) = config.get("env").and_then(serde_json::Value::as_object) {
            let pairs = env
                .iter()
                .filter_map(|(k, v)| {
                    v.as_str().map(|value| {
                        format!(
                            "{} = {}",
                            Self::format_toml_key_segment_for_cli(k),
                            Self::format_toml_string_for_cli(value)
                        )
                    })
                })
                .collect::<Vec<_>>();
            if !pairs.is_empty() {
                args.push("-c".to_string());
                args.push(format!("mcp_servers.{key}.env={{{}}}", pairs.join(", ")));
            }
        }
        Self::push_mcp_enabled_override(args, name, true);
        true
    }

    fn configured_mcp_server_names_from_config_path(path: &Path) -> BTreeSet<String> {
        let Ok(content) = fs::read_to_string(path) else {
            return BTreeSet::new();
        };
        let Ok(root) = content.parse::<toml::Value>() else {
            return BTreeSet::new();
        };
        root.get("mcp_servers")
            .and_then(toml::Value::as_table)
            .map(|servers| servers.keys().cloned().collect())
            .unwrap_or_default()
    }

    /// hub 覆盖的服务器里，用户 config.toml 自己也配了的那些要显式禁用，否则同一组工具
    /// 会和 `ccpanes-hub` 并排加载两次（docs/113）。只禁真实存在的段：对不存在的名字写
    /// `enabled=false` 会凭空造出一个缺 command/url 的表，Codex 启动时报错。
    fn hub_covered_names_to_disable(
        covered: &[String],
        configured: &BTreeSet<String>,
    ) -> Vec<String> {
        covered
            .iter()
            .filter(|name| configured.contains(*name))
            .cloned()
            .collect()
    }

    fn configured_mcp_server_names(ctx: &CliAdapterContext) -> BTreeSet<String> {
        // 用这次会话实际的 CODEX_HOME（登录账号目录，或用户自定义的 CODEX_HOME 环境变量），
        // 而非硬编码 ~/.codex，确保禁用列表枚举的是 Codex 实际加载的 config。
        let Some(home) = Self::codex_home(ctx) else {
            return BTreeSet::new();
        };
        Self::configured_mcp_server_names_from_config_path(&home.join("config.toml"))
    }

    fn push_mcp_isolation_overrides_for_names(
        args: &mut Vec<String>,
        allowed_server_ids: &[String],
        configured_server_names: BTreeSet<String>,
    ) {
        let allowed = allowed_server_ids
            .iter()
            .map(String::as_str)
            .collect::<HashSet<_>>();
        let mut server_names = configured_server_names;
        server_names.extend(allowed_server_ids.iter().cloned());
        server_names.insert("ccpanes".to_string());

        for name in server_names {
            if !allowed.contains(name.as_str()) {
                Self::push_mcp_enabled_override(args, &name, false);
            }
        }
    }

    pub(super) fn push_mcp_isolation_overrides(args: &mut Vec<String>, ctx: &CliAdapterContext) {
        if !ctx.disable_unlisted_mcp_servers {
            return;
        }
        Self::push_mcp_isolation_overrides_for_names(
            args,
            &ctx.allowed_mcp_server_ids,
            Self::configured_mcp_server_names(ctx),
        );
    }
}

fn launches_codex_directly(ctx: &CliAdapterContext) -> bool {
    ctx.command_override().is_none_or(|command| {
        std::path::Path::new(command)
            .file_stem()
            .is_some_and(|stem| stem.eq_ignore_ascii_case("codex"))
    })
}

#[cfg(test)]
#[path = "mcp_overrides_tests.rs"]
mod tests;
