//! 调用方附加的 HTTP MCP server（`CreateSessionRequest.extra_mcp_servers`）。
//!
//! 典型用法：Mac 在远程设备上启动 Claude，同时让它拿到一条指回 Mac orchestrator 的
//! `ccpanes-mac`。这些条目只作用于这一次启动：
//! - 不经共享 MCP 库、不走 Hub（它们不是库里的 server）；
//! - `skip_mcp` 或启动档 MCP 模式为 Disabled 时整组跳过；
//! - 名字和本次已注入的 server（`ccpanes`、共享、工作空间层、hub）冲突时已有的赢；
//! - 只进 CLI 需要的每会话 MCP 配置，不落启动历史 / 会话快照。
//!
//! 日志里只出现名字、序号和原因；请求头的值与 URL 的 query 一律不打。

use std::collections::{BTreeMap, HashMap, HashSet};

use tracing::{debug, warn};

use crate::models::ExtraMcpServer;

/// 一次启动最多接受的附加 server 数。
pub(crate) const MAX_EXTRA_MCP_SERVERS: usize = 4;
/// 所有附加 server 请求头值的总字节上限。
pub(crate) const MAX_EXTRA_MCP_HEADER_BYTES: usize = 4096;
const MAX_NAME_LEN: usize = 40;
const RESERVED_NAME: &str = "ccpanes";

/// `^[a-z0-9][a-z0-9_-]{0,39}$`
fn valid_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    let Some(first) = bytes.first() else {
        return false;
    };
    bytes.len() <= MAX_NAME_LEN
        && (first.is_ascii_lowercase() || first.is_ascii_digit())
        && bytes
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'_' || *b == b'-')
}

fn valid_url(url: &str) -> bool {
    url::Url::parse(url).is_ok_and(|parsed| {
        matches!(parsed.scheme(), "http" | "https") && parsed.host_str().is_some()
    })
}

fn valid_headers(headers: &BTreeMap<String, String>) -> bool {
    headers.iter().all(|(name, value)| {
        axum::http::HeaderName::from_bytes(name.as_bytes()).is_ok()
            && axum::http::HeaderValue::from_str(value).is_ok()
    })
}

/// 校验调用方给的附加 server，丢掉不合格的（逐条 `warn!`，不打请求头值 / URL query）。
///
/// `existing_names` 是本次启动已经注入的 server 名；同名的附加条目被丢弃（已有的赢）。
/// 保留顺序；超过 [`MAX_EXTRA_MCP_SERVERS`] 条或请求头值总字节超过
/// [`MAX_EXTRA_MCP_HEADER_BYTES`] 的后续条目被丢弃。
pub(crate) fn validate_extra_mcp_servers(
    requested: &[ExtraMcpServer],
    existing_names: &HashSet<String>,
) -> Vec<ExtraMcpServer> {
    let mut accepted: Vec<ExtraMcpServer> = Vec::new();
    let mut header_bytes = 0usize;
    for (index, server) in requested.iter().enumerate() {
        let reason = if !valid_name(&server.name) {
            Some("invalid name")
        } else if server.name == RESERVED_NAME {
            Some("reserved name")
        } else if existing_names.contains(&server.name)
            || accepted.iter().any(|kept| kept.name == server.name)
        {
            Some("name already injected for this launch")
        } else if !valid_url(&server.url) {
            Some("url must be http(s)")
        } else if !valid_headers(&server.headers) {
            Some("invalid header name or value")
        } else if accepted.len() >= MAX_EXTRA_MCP_SERVERS {
            Some("too many extra MCP servers")
        } else if header_bytes + server.headers.values().map(String::len).sum::<usize>()
            > MAX_EXTRA_MCP_HEADER_BYTES
        {
            Some("header values exceed the size limit")
        } else {
            None
        };
        match reason {
            Some(reason) => warn!(
                index,
                // 名字不合法时可能是任意内容，只报长度
                name = valid_name(&server.name).then_some(server.name.as_str()),
                name_len = server.name.len(),
                header_names = ?server.headers.keys().collect::<Vec<_>>(),
                reason,
                "create_session: dropping caller-supplied extra MCP server"
            ),
            None => {
                header_bytes += server.headers.values().map(String::len).sum::<usize>();
                accepted.push(server.clone());
            }
        }
    }
    accepted
}

/// 本次启动已经会注入的 server 名：ccpanes、hub、共享 MCP、工作空间 / 项目层。
pub(super) fn already_injected_mcp_names(
    shared_mcp_urls: &HashMap<String, String>,
    workspace_mcp_servers: &BTreeMap<String, serde_json::Value>,
) -> HashSet<String> {
    [
        RESERVED_NAME,
        crate::services::mcp_hub::injection::HUB_SERVER_NAME,
    ]
    .into_iter()
    .map(str::to_string)
    .chain(shared_mcp_urls.keys().cloned())
    .chain(workspace_mcp_servers.keys().cloned())
    .collect()
}

/// 本次启动最终要加的附加 server：`name → url` 与 `name → 远程规格`，形状同共享远程 MCP，
/// 好直接并进 adapter 的 `shared_mcp_urls` / `shared_mcp_remote`。
/// 不派生 Debug：`remote` 里有请求头的值。
#[derive(Clone, Default)]
pub(super) struct ExtraMcpInjection {
    pub(super) urls: BTreeMap<String, String>,
    pub(super) remote: BTreeMap<String, cc_cli_adapters::RemoteMcpSpec>,
}

/// 解析附加 server 时需要的本次启动上下文。
pub(super) struct ExtraMcpScope<'a> {
    pub(super) skip_mcp: bool,
    pub(super) cli_tool: &'a str,
    pub(super) runtime_kind: &'a str,
    pub(super) injection_profile: &'a cc_cli_adapters::InjectionProfile,
    pub(super) existing_names: HashSet<String>,
}

impl ExtraMcpInjection {
    /// 校验 + 按 CLI / 运行时能力过滤。到不了这个 CLI 的条目只记 debug 后跳过。
    pub(super) fn resolve(requested: &[ExtraMcpServer], scope: ExtraMcpScope<'_>) -> Self {
        let mut injection = Self::default();
        if requested.is_empty() {
            return injection;
        }
        if scope.skip_mcp {
            debug!(
                count = requested.len(),
                "create_session: MCP disabled for this launch; extra MCP servers skipped"
            );
            return injection;
        }
        if scope.runtime_kind == "ssh" {
            debug!(
                count = requested.len(),
                "create_session: SSH launches get no MCP injection; extra MCP servers skipped"
            );
            return injection;
        }
        for server in validate_extra_mcp_servers(requested, &scope.existing_names) {
            let has_headers = !server.headers.is_empty();
            if !scope.injection_profile.remote_mcp_supported(
                "http",
                has_headers,
                scope.runtime_kind,
            ) {
                debug!(
                    name = %server.name,
                    cli_tool = scope.cli_tool,
                    runtime = scope.runtime_kind,
                    has_headers,
                    "create_session: CLI cannot take this HTTP MCP server; extra MCP server skipped"
                );
                continue;
            }
            injection.remote.insert(
                server.name.clone(),
                cc_cli_adapters::RemoteMcpSpec {
                    transport: "http".to_string(),
                    headers: server.headers,
                },
            );
            injection.urls.insert(server.name, server.url);
        }
        injection
    }

    #[cfg(test)]
    pub(super) fn is_empty(&self) -> bool {
        self.urls.is_empty()
    }

    /// 并进 adapter 的共享远程 MCP 映射。隔离型启动档（只放行选中的 server）下把名字加进
    /// 放行列表，免得 adapter 的隔离逻辑把它们当「未选中」禁掉。已有同名条目不覆盖。
    pub(super) fn merge_into(
        &self,
        urls: &mut HashMap<String, String>,
        remote: &mut BTreeMap<String, cc_cli_adapters::RemoteMcpSpec>,
        allowed_ids: Option<&mut Vec<String>>,
    ) {
        let mut added = Vec::new();
        for (name, url) in &self.urls {
            if urls.contains_key(name) {
                continue;
            }
            urls.insert(name.clone(), url.clone());
            if let Some(spec) = self.remote.get(name) {
                remote.insert(name.clone(), spec.clone());
            }
            added.push(name.clone());
        }
        if let Some(allowed) = allowed_ids {
            for name in added {
                if !allowed.contains(&name) {
                    allowed.push(name);
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "extra_mcp_tests.rs"]
mod tests;
