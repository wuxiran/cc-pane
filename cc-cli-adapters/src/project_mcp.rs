//! 通用的项目级 MCP 注入（docs/110 批 2）。
//!
//! 没有按次启动 MCP 参数的 CLI，唯一的注入面是它原生读取的项目级配置文件。本模块把
//! 「本次启动的有效 MCP 集合」按各 CLI 的方言渲染进那份文件，并沿用
//! [`crate::mcp_file_injection`] 的收据契约（只动自己写过的条目、语义不变零写入、损坏即停）。
//! 新增的三件事：
//!
//! - **方言**（[`McpDialect`]）：文件路径、JSON / TOML、顶层键、远程 URL 键名
//!   （`url` / `serverUrl` / `httpUrl`）、SSE 怎么表达、请求头、环境变量引用语法。
//! - **不落秘密**：CLI 能在配置里展开环境变量时，ccpanes 的端口 / token / launchId 与远程
//!   MCP 的请求头都写成占位符，真实值经本次进程的环境变量注入（每个会话展开成自己的值，
//!   同项目并发会话共用一份文件也不会串身份）。不能展开的 CLI 用 cc-panes-ctl stdio 代理：
//!   代理从继承的 `CC_PANES_DATA_DIR` / `CC_PANES_LAUNCH_ID` 找实例与身份，文件里没有秘密。
//! - **回收与排除**：写入后把文件加进 `.git/info/exclude`（仓库存在时），已被 git 跟踪的
//!   文件不写（不弄脏用户的仓库）；每个会话记一份租约，会话结束时最后一个租约负责按收据
//!   清掉我们的条目（[`release_session`]）。

use std::collections::{BTreeMap, HashMap};
use std::path::Path;

use serde_json::{json, Value};
use tracing::{info, warn};

use crate::mcp_file_injection::{is_valid_server_name, CCPANES_SERVER_NAME};
use crate::project_mcp_files::{self, ProjectTarget};
use crate::CliAdapterContext;

/// 远程 MCP 条目的字段形态。
#[derive(Debug, Clone, Copy)]
pub struct RemoteShape {
    /// URL 的键名：`url` / `serverUrl` / `httpUrl`。
    pub url_key: &'static str,
    /// 额外的类型字段（`("type","http")`、`("transport","sse")`），None = 只靠 URL 键判定。
    pub kind: Option<(&'static str, &'static str)>,
}

/// 一个 CLI 的项目级 MCP 方言。
#[derive(Clone, Copy)]
pub struct McpDialect {
    pub target: ProjectTarget,
    /// stdio 条目额外的类型字段（Cursor 要求 `"type":"stdio"`）。
    pub stdio_kind: Option<(&'static str, &'static str)>,
    /// Streamable HTTP；None = 不支持。
    pub http: Option<RemoteShape>,
    /// 旧 SSE；None = 不支持。
    pub sse: Option<RemoteShape>,
    /// 远程条目能否带请求头。
    pub headers: bool,
    /// 配置里环境变量引用的写法（`${env:X}`、`${X}`）；None = 不展开。
    pub env_ref: Option<fn(&str) -> String>,
    /// 每个条目追加的固定字段（Grok 的 `enabled = true`）。
    pub enabled_field: Option<&'static str>,
    /// 远程条目「从环境变量取 bearer token」的键（Kimi 的 `bearerTokenEnvVar`）：
    /// 不能展开环境变量时，ccpanes 的 token 靠它不落盘。
    pub bearer_env_key: Option<&'static str>,
    /// stdio 子进程的环境被 CLI 清洗时（Gemini 会删敏感变量），在 `env` 块里显式转发
    /// ctl 代理需要的变量，值为该 CLI 的引用写法（`$VAR`）。
    pub proxy_env_ref: Option<fn(&str) -> String>,
    /// 共享 MCP 优先用原始 stdio 定义（绕过 HTTP 桥，兼容只认 stdio 的旧版 jcode）。
    pub shared_stdio_source: bool,
    /// adapter 自己用按次启动的白名单参数实现隔离（Gemini `--allowed-mcp-server-names`），
    /// 写入器不再告警「隔离做不到」（docs/110 批 3）。
    pub launch_allowlist: bool,
    /// 项目文件写在哪个目录：true = CLI 的启动目录（[`CliAdapterContext::launch_dir`]，CLI 从
    /// cwd 读项目配置）；false = `project_path`（CLI 经参数钉死了工作区，Cursor `--workspace`）。
    pub at_launch_dir: bool,
    /// CLI 只认 git 仓库根的项目文件（Kimi Code：仓库子目录里读的是仓库根的那份）：
    /// 启动目录在仓库里但不是仓库根时不写。
    pub reads_git_root: bool,
    /// 按会话的配置文件通道（不往用户目录写任何东西，优先于项目文件）。
    pub session_file: Option<SessionFile>,
}

/// 按会话配置文件通道：本次的条目渲染进 `<data_dir>/cli-adapters/session-mcp/<会话>/<file_name>`，
/// 经环境变量 `env` 指给 CLI；会话结束由 [`release_session`] 删除。
#[derive(Clone, Copy)]
pub struct SessionFile {
    pub env: &'static str,
    pub file_name: &'static str,
    /// 这个环境变量原本指向（或缺省指向）的文件：它的内容作为底，本次条目叠在上面，
    /// 换掉指向不会丢掉原有设置。
    pub base_path: fn() -> Option<std::path::PathBuf>,
}

impl McpDialect {
    /// 本次启动该写的项目目录（见 [`McpDialect::at_launch_dir`]）。
    pub fn project_dir<'a>(&self, ctx: &'a CliAdapterContext) -> &'a str {
        if self.at_launch_dir {
            ctx.launch_dir()
        } else {
            ctx.project_path.trim()
        }
    }
}

pub fn env_ref_dollar_brace(name: &str) -> String {
    format!("${{{name}}}")
}

pub fn env_ref_cursor(name: &str) -> String {
    format!("${{env:{name}}}")
}

pub fn env_ref_dollar(name: &str) -> String {
    format!("${name}")
}

/// ctl 代理在 Auto 模式下读取的变量（cc-panes-ctl cli.rs / discovery.rs）。
const PROXY_ENV_KEYS: [&str; 2] = ["CC_PANES_DATA_DIR", "CC_PANES_LAUNCH_ID"];

/// 与方言无关的 server 描述（从 Claude 形状的层条目 / 共享表 / ccpanes 汇总而来）。
#[derive(Debug, Clone, PartialEq)]
pub enum ServerSpec {
    Stdio {
        command: String,
        args: Vec<String>,
        env: BTreeMap<String, String>,
    },
    Remote {
        sse: bool,
        url: String,
        headers: BTreeMap<String, String>,
    },
}

impl ServerSpec {
    /// Claude 形状 `{command,args,env}` / `{type,url,headers}` → 中立描述。
    pub fn from_claude_entry(value: &Value) -> Option<Self> {
        let strings = |key: &str| -> BTreeMap<String, String> {
            value
                .get(key)
                .and_then(Value::as_object)
                .map(|map| {
                    map.iter()
                        .filter_map(|(k, v)| v.as_str().map(|v| (k.clone(), v.to_string())))
                        .collect()
                })
                .unwrap_or_default()
        };
        if let Some(command) = value.get("command").and_then(Value::as_str) {
            let args = value
                .get("args")
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default();
            return Some(Self::Stdio {
                command: command.to_string(),
                args,
                env: strings("env"),
            });
        }
        let url = value.get("url").and_then(Value::as_str)?;
        let sse = value.get("type").and_then(Value::as_str) == Some("sse");
        Some(Self::Remote {
            sse,
            url: url.to_string(),
            headers: strings("headers"),
        })
    }
}

/// ccpanes 内置 MCP 的注入方式（由 adapter 决定）。
#[derive(Debug, Clone, PartialEq)]
pub enum CcpanesEntry {
    /// 本次不注入。
    None,
    /// 经 ctl stdio 代理（文件里只有命令，身份与实例来自继承的环境变量）。
    Proxy { command: String },
    /// HTTP 直连（端口 / token / launchId 按方言写成占位符或字面值）。
    Http,
}

/// 不能展开环境变量的 CLI：优先 ctl stdio 代理（身份与实例来自继承的环境变量），
/// 代理不可用时退回 HTTP 直连。
pub fn ccpanes_proxy_or_http(ctx: &CliAdapterContext) -> CcpanesEntry {
    if !ctx.wants_ccpanes_mcp() {
        return CcpanesEntry::None;
    }
    if let Some(proxy) = crate::mcp_proxy_invocation(ctx) {
        return CcpanesEntry::Proxy {
            command: proxy.command,
        };
    }
    if ctx.orchestrator_port.is_some() && ctx.orchestrator_token.is_some() {
        CcpanesEntry::Http
    } else {
        CcpanesEntry::None
    }
}

/// 能展开环境变量的 CLI：HTTP 直连，端口 / token / launchId 都是占位符。
pub fn ccpanes_http(ctx: &CliAdapterContext) -> CcpanesEntry {
    let ready = ctx.orchestrator_port.is_some() && ctx.orchestrator_token.is_some();
    if ctx.wants_ccpanes_mcp() && ready {
        CcpanesEntry::Http
    } else {
        CcpanesEntry::None
    }
}

/// 渲染结果：写进文件的条目 + 本次进程要注入的环境变量。
#[derive(Debug, Default)]
pub struct RenderedMcp {
    pub servers: BTreeMap<String, Value>,
    pub env: HashMap<String, String>,
    /// 因传输方式不被该 CLI 支持而跳过的名字（warn 用）。
    pub skipped: Vec<String>,
}

/// 汇总本次启动的有效集合（层 < 共享 < ccpanes，与 claude.rs 的合并顺序一致）并按方言渲染。
pub fn render_for_launch(
    ctx: &CliAdapterContext,
    dialect: &McpDialect,
    ccpanes: &CcpanesEntry,
) -> RenderedMcp {
    let mut rendered = RenderedMcp::default();
    if ctx.skip_mcp {
        return rendered;
    }
    let mut specs: BTreeMap<String, ServerSpec> = BTreeMap::new();
    for (name, value) in ctx.allowed_workspace_mcp_servers() {
        if let Some(spec) = ServerSpec::from_claude_entry(value) {
            specs.insert(name.clone(), spec);
        }
    }
    for (name, url) in &ctx.shared_mcp_urls {
        let stdio_source = dialect
            .shared_stdio_source
            .then(|| ctx.shared_mcp_stdio.get(name))
            .flatten()
            .and_then(ServerSpec::from_claude_entry);
        if let Some(spec) = stdio_source {
            specs.insert(name.clone(), spec);
            continue;
        }
        let spec = match ctx.shared_mcp_remote.get(name) {
            Some(remote) => ServerSpec::Remote {
                sse: remote.transport == "sse",
                url: url.clone(),
                headers: remote.headers.clone(),
            },
            None => ServerSpec::Remote {
                sse: false,
                url: url.clone(),
                headers: BTreeMap::new(),
            },
        };
        specs.insert(name.clone(), spec);
    }
    specs.remove(CCPANES_SERVER_NAME);
    for (name, spec) in specs {
        if !is_valid_server_name(&name) {
            rendered.skipped.push(name);
            continue;
        }
        match render_entry(&name, &spec, dialect, &mut rendered.env) {
            Some(value) => {
                rendered.servers.insert(name, value);
            }
            None => rendered.skipped.push(name),
        }
    }
    if let Some(entry) = render_ccpanes(ctx, dialect, ccpanes, &mut rendered.env) {
        rendered
            .servers
            .insert(CCPANES_SERVER_NAME.to_string(), entry);
    }
    rendered
}

fn render_entry(
    name: &str,
    spec: &ServerSpec,
    dialect: &McpDialect,
    env: &mut HashMap<String, String>,
) -> Option<Value> {
    let mut entry = serde_json::Map::new();
    match spec {
        ServerSpec::Stdio {
            command,
            args,
            env: vars,
        } => {
            if let Some((key, kind)) = dialect.stdio_kind {
                entry.insert(key.to_string(), json!(kind));
            }
            entry.insert("command".to_string(), json!(command));
            entry.insert("args".to_string(), json!(args));
            if !vars.is_empty() {
                entry.insert("env".to_string(), json!(vars));
            }
        }
        ServerSpec::Remote { sse, url, headers } => {
            let shape = if *sse { dialect.sse? } else { dialect.http? };
            if !headers.is_empty() && !dialect.headers {
                return None;
            }
            if let Some((key, kind)) = shape.kind {
                entry.insert(key.to_string(), json!(kind));
            }
            entry.insert(shape.url_key.to_string(), json!(url));
            if !headers.is_empty() {
                let values: BTreeMap<String, String> = headers
                    .iter()
                    .map(|(header, value)| {
                        (
                            header.clone(),
                            secret_value(name, header, value, dialect, env),
                        )
                    })
                    .collect();
                entry.insert("headers".to_string(), json!(values));
            }
        }
    }
    if let Some(field) = dialect.enabled_field {
        entry.insert(field.to_string(), json!(true));
    }
    Some(Value::Object(entry))
}

/// 能展开环境变量的方言：请求头写成占位符，真实值经进程环境注入（名字由 server+header
/// 决定，文件内容对所有会话一致）。否则只能写字面值（文件已排除出 git）。
fn secret_value(
    server: &str,
    header: &str,
    value: &str,
    dialect: &McpDialect,
    env: &mut HashMap<String, String>,
) -> String {
    let Some(env_ref) = dialect.env_ref else {
        return value.to_string();
    };
    let key = format!(
        "CC_PANES_MCP_HEADER_{}_{}",
        env_token(server),
        env_token(header)
    );
    env.insert(key.clone(), value.to_string());
    env_ref(&key)
}

fn env_token(raw: &str) -> String {
    raw.chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() {
                ch.to_ascii_uppercase()
            } else {
                '_'
            }
        })
        .collect()
}

fn render_ccpanes(
    ctx: &CliAdapterContext,
    dialect: &McpDialect,
    ccpanes: &CcpanesEntry,
    env: &mut HashMap<String, String>,
) -> Option<Value> {
    if !ctx.wants_ccpanes_mcp() {
        return None;
    }
    let launch_id = ctx
        .launch_id
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty());
    match ccpanes {
        CcpanesEntry::None => None,
        CcpanesEntry::Proxy { command } => {
            // 代理在 Auto 模式下读 CC_PANES_DATA_DIR / CC_PANES_LAUNCH_ID（cc-panes-ctl
            // cli.rs / discovery.rs）。终端服务本来就注入这两个变量，这里再显式带上一份，
            // 让 adapter 的输出自洽（也是诚实守卫的证据）。
            env.insert(
                "CC_PANES_DATA_DIR".to_string(),
                ctx.data_dir.to_string_lossy().into_owned(),
            );
            if let Some(id) = launch_id {
                env.insert("CC_PANES_LAUNCH_ID".to_string(), id.to_string());
            }
            let forwarded = dialect
                .proxy_env_ref
                .map(|env_ref| {
                    PROXY_ENV_KEYS
                        .iter()
                        .map(|key| (key.to_string(), env_ref(key)))
                        .collect()
                })
                .unwrap_or_default();
            let spec = ServerSpec::Stdio {
                command: command.clone(),
                args: vec!["mcp-proxy".to_string()],
                env: forwarded,
            };
            render_entry(CCPANES_SERVER_NAME, &spec, dialect, env)
        }
        CcpanesEntry::Http => {
            let (port, token) = (ctx.orchestrator_port?, ctx.orchestrator_token.as_deref()?);
            let spec = match dialect.env_ref {
                Some(env_ref) => {
                    env.insert("CC_PANES_API_PORT".to_string(), port.to_string());
                    env.insert("CC_PANES_API_TOKEN".to_string(), token.to_string());
                    let mut url = format!("http://127.0.0.1:{}/mcp", env_ref("CC_PANES_API_PORT"));
                    if let Some(id) = launch_id {
                        env.insert("CC_PANES_LAUNCH_ID".to_string(), id.to_string());
                        url.push_str(&format!("?launchId={}", env_ref("CC_PANES_LAUNCH_ID")));
                    }
                    let auth = format!("Bearer {}", env_ref("CC_PANES_API_TOKEN"));
                    ServerSpec::Remote {
                        sse: false,
                        url,
                        headers: BTreeMap::from([("Authorization".to_string(), auth)]),
                    }
                }
                // 不能展开但能从环境变量取 bearer（Kimi）：token 不落盘，不带 launchId。
                None if dialect.bearer_env_key.is_some() => {
                    env.insert("CC_PANES_API_TOKEN".to_string(), token.to_string());
                    let shape = dialect.http?;
                    let mut entry = serde_json::Map::new();
                    if let Some((key, kind)) = shape.kind {
                        entry.insert(key.to_string(), json!(kind));
                    }
                    entry.insert(
                        shape.url_key.to_string(),
                        json!(format!("http://127.0.0.1:{port}/mcp")),
                    );
                    entry.insert(
                        dialect.bearer_env_key?.to_string(),
                        json!("CC_PANES_API_TOKEN"),
                    );
                    return Some(Value::Object(entry));
                }
                // 不能展开：字面 token（文件已排除出 git）、不带 launchId（共享文件里的 id
                // 会被并发会话覆盖）。
                None => ServerSpec::Remote {
                    sse: false,
                    url: format!("http://127.0.0.1:{port}/mcp?token={token}"),
                    headers: BTreeMap::from([(
                        "Authorization".to_string(),
                        format!("Bearer {token}"),
                    )]),
                },
            };
            // ccpanes 自己的请求头不再二次占位
            let plain = McpDialect {
                env_ref: None,
                ..*dialect
            };
            render_entry(CCPANES_SERVER_NAME, &spec, &plain, env)
        }
    }
}

/// [`sync_for_launch`] 的结果。
#[derive(Debug, Default)]
pub struct LaunchMcp {
    /// 本次进程要注入的环境变量（占位符的真实值、代理需要的实例 / 身份）。
    pub env: HashMap<String, String>,
    /// 项目文件里有本次启动的条目（CLI 需要信任工作区等前置时据此判断）。
    pub active: bool,
    /// 本次启动渲染出的 server 名（隔离白名单要放行它们）。
    pub servers: Vec<String>,
}

/// 每会话 MCP 配置文件的根：`<data_dir>/cli-adapters/session-mcp/`。
pub fn session_mcp_root(data_dir: &Path) -> std::path::PathBuf {
    data_dir.join("cli-adapters").join("session-mcp")
}

fn session_mcp_dir(data_dir: &Path, session_id: &str) -> Option<std::path::PathBuf> {
    let safe = !session_id.is_empty()
        && session_id
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_');
    safe.then(|| session_mcp_root(data_dir).join(session_id))
}

/// adapter 入口。优先按会话文件通道（[`McpDialect::session_file`]，什么都不写进用户目录）；
/// 否则写项目文件，但只写进**已登记的项目 / 工作空间根**（且就是 CLI 的启动目录），绝不写
/// `$HOME`、`/` 或它们之上的目录；不满足时不注入并推一条启动提示。项目文件按同目录所有有效
/// 租约的并集写，并发会话互不冲掉。任何失败只 warn 不阻断启动。
pub fn sync_for_launch(
    ctx: &CliAdapterContext,
    dialect: &McpDialect,
    ccpanes: &CcpanesEntry,
) -> LaunchMcp {
    let rendered = render_for_launch(ctx, dialect, ccpanes);
    let cli_id = dialect.target.cli_id;
    if !rendered.skipped.is_empty() {
        warn!(cli_id, servers = ?rendered.skipped, "project MCP: servers this CLI cannot consume were skipped");
    }
    if ctx.disable_unlisted_mcp_servers && !dialect.launch_allowlist {
        warn!(cli_id, "MCP isolation requested but this CLI has no per-launch disable channel; user-configured servers stay loaded");
    }
    if let Some(channel) = dialect.session_file {
        return sync_session_file(ctx, dialect, &channel, rendered);
    }
    let dir = Path::new(dialect.project_dir(ctx));
    if dir.as_os_str().is_empty() {
        return LaunchMcp::default();
    }
    if let Err(reason) = project_file_allowed(ctx, dialect, dir) {
        if !rendered.servers.is_empty() {
            warn!(cli_id, dir = %dir.display(), reason, "project MCP: refusing to write outside a registered project / workspace root");
            crate::launch_notices::push(
                &ctx.session_id,
                crate::launch_notices::LaunchNotice {
                    kind: crate::launch_notices::MCP_NOT_INJECTED,
                    reason,
                    message: format!(
                        "这次没注入 MCP：启动目录不是项目或工作空间根目录（{cli_id}：{}）",
                        dir.display()
                    ),
                },
            );
        }
        return LaunchMcp::default();
    }
    // 读租约 → 合并 → 写项目文件 / 收据 → 记租约必须整段串行（跨进程：桌面端与 daemon 都会
    // 启动会话）：否则同时启动的两个会话读到同一份旧租约，后写的把先写的条目冲掉。
    let _lock = project_mcp_files::lock_project(&ctx.data_dir, cli_id, dir);
    // 同目录的其他活会话想要的条目也留着：后启动的会话（哪怕关了 MCP）不会把它们冲掉。
    let (_, others) =
        project_mcp_files::other_lease_servers(&ctx.data_dir, cli_id, dir, &ctx.session_id);
    let mut desired = others;
    for (name, value) in &rendered.servers {
        desired.insert(name.clone(), value.clone());
    }
    match project_mcp_files::sync(&dialect.target, dir, &desired) {
        Ok(outcome) if outcome.skipped_tracked => LaunchMcp::default(),
        Ok(outcome) => {
            if outcome.written {
                info!(
                    cli_id,
                    injected = outcome.injected,
                    removed = outcome.removed,
                    "project MCP config synced"
                );
            }
            let active = !rendered.servers.is_empty();
            if active {
                project_mcp_files::write_lease(
                    &ctx.data_dir,
                    &ctx.session_id,
                    cli_id,
                    dir,
                    &rendered.servers,
                );
            }
            LaunchMcp {
                env: rendered.env,
                active,
                servers: rendered.servers.keys().cloned().collect(),
            }
        }
        Err(error) => {
            warn!(cli_id, %error, "project MCP: failed to sync (continuing without injection)");
            LaunchMcp::default()
        }
    }
}

fn normalized(path: &Path) -> std::path::PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| {
        let text = path.to_string_lossy();
        let trimmed = text.trim_end_matches(['/', '\\']);
        std::path::PathBuf::from(if trimmed.is_empty() {
            text.as_ref()
        } else {
            trimmed
        })
    })
}

/// 项目文件能不能写进 `dir`：Err 为原因代码（也是启动提示的 reason）。
pub fn project_file_allowed(
    ctx: &CliAdapterContext,
    dialect: &McpDialect,
    dir: &Path,
) -> Result<(), &'static str> {
    let dir = normalized(dir);
    if dir.parent().is_none() {
        return Err("filesystemRoot");
    }
    if let Some(home) = dirs::home_dir() {
        // home 也要走同样的规范化：Windows 上 canonicalize 产出 `\\?\C:\…`，
        // 只规范化一边会让 starts_with 永远不成立，主目录就被放行了。
        if normalized(&home).starts_with(&dir) {
            // `$HOME` 本身或它之上的目录（/Users）
            return Err("homeDir");
        }
    }
    if dialect.at_launch_dir && normalized(Path::new(ctx.launch_dir())) != dir {
        return Err("launchDirMismatch");
    }
    let registered = ctx
        .registered_roots()
        .iter()
        .any(|root| normalized(root) == dir);
    if !registered {
        return Err("launchDirNotRegistered");
    }
    if dialect.reads_git_root {
        let toplevel = project_mcp_files::git(&dir, &["rev-parse", "--show-toplevel"])
            .filter(|output| output.status.success())
            .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_string())
            .filter(|top| !top.is_empty());
        if let Some(top) = toplevel {
            if normalized(Path::new(&top)) != dir {
                return Err("gitRootMismatch");
            }
        }
    }
    Ok(())
}

/// 按会话文件通道：底文件（CLI 原本读的那份）+ 本次条目 → 本会话目录里的一份新文件。
fn sync_session_file(
    ctx: &CliAdapterContext,
    dialect: &McpDialect,
    channel: &SessionFile,
    rendered: RenderedMcp,
) -> LaunchMcp {
    let cli_id = dialect.target.cli_id;
    if rendered.servers.is_empty() {
        return LaunchMcp::default();
    }
    let Some(dir) = session_mcp_dir(&ctx.data_dir, &ctx.session_id) else {
        return LaunchMcp::default();
    };
    collect_stale_session_dirs(&ctx.data_dir, &ctx.session_id);
    let base = (channel.base_path)()
        .and_then(|path| std::fs::read_to_string(path).ok())
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .filter(Value::is_object);
    let mut doc = base.unwrap_or_else(|| json!({}));
    let root = doc.as_object_mut().expect("object checked above");
    let servers = root
        .entry(dialect.target.servers_key)
        .or_insert_with(|| json!({}));
    if !servers.is_object() {
        *servers = json!({});
    }
    let servers = servers.as_object_mut().expect("object just ensured");
    for (name, value) in &rendered.servers {
        servers.insert(name.clone(), value.clone());
    }
    let path = dir.join(channel.file_name);
    let text = match serde_json::to_string_pretty(&doc) {
        Ok(text) => text,
        Err(error) => {
            warn!(cli_id, %error, "session MCP: failed to serialize");
            return LaunchMcp::default();
        }
    };
    if let Err(error) = crate::atomic_file::write_atomic(&path, text) {
        warn!(cli_id, %error, "session MCP: failed to write per-session config (continuing without injection)");
        return LaunchMcp::default();
    }
    let mut env = rendered.env;
    env.insert(channel.env.to_string(), path.to_string_lossy().into_owned());
    info!(cli_id, file = %path.display(), "session MCP config written");
    LaunchMcp {
        env,
        active: true,
        servers: rendered.servers.keys().cloned().collect(),
    }
}

/// 崩溃遗留的每会话目录：超过租约 TTL 没动过的回收（当前会话除外）。
fn collect_stale_session_dirs(data_dir: &Path, current: &str) {
    let Ok(entries) = std::fs::read_dir(session_mcp_root(data_dir)) else {
        return;
    };
    let now = std::time::SystemTime::now();
    for entry in entries.flatten() {
        if entry.file_name().to_string_lossy() == current {
            continue;
        }
        let stale = entry
            .metadata()
            .and_then(|meta| meta.modified())
            .ok()
            .and_then(|modified| now.duration_since(modified).ok())
            .is_some_and(|age| age > project_mcp_files::LEASE_TTL);
        if stale {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

/// 会话真正结束时调用（终端服务的会话清理）：删掉本会话的按会话配置；删掉本会话租约，
/// 把项目文件同步成其余有效租约的并集（没有别的租约时即按收据清空我们的条目）。
pub fn release_session(data_dir: &Path, session_id: &str) {
    if let Some(dir) = session_mcp_dir(data_dir, session_id) {
        if dir.is_dir() {
            let _ = std::fs::remove_dir_all(&dir);
        }
    }
    let Some((cli_id, project)) = project_mcp_files::peek_lease(data_dir, session_id) else {
        return;
    };
    // 删租约 → 读其余租约 → 重写项目文件与启动同锁，否则会和并发启动互相覆盖。
    let _lock = project_mcp_files::lock_project(data_dir, &cli_id, &project);
    if project_mcp_files::take_lease(data_dir, session_id).is_none() {
        return;
    }
    let Some(dialect) = crate::project_mcp_dialects::dialect_for(&cli_id) else {
        return;
    };
    let (_, remaining) =
        project_mcp_files::other_lease_servers(data_dir, &cli_id, &project, session_id);
    if let Err(error) = project_mcp_files::sync(&dialect.target, &project, &remaining) {
        warn!(cli_id, %error, "project MCP: failed to resync after a session ended");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project_mcp_dialects::{CURSOR, GROK, KIMI};

    /// 只做判定、不写文件：`$HOME`、它之上的目录与 `/` 即便被登记也不写。
    #[test]
    fn home_and_filesystem_root_are_never_project_file_targets() {
        let temp = tempfile::tempdir().unwrap();
        let mut ctx = crate::tests_support::bare_context(temp.path());
        let home = dirs::home_dir().expect("home dir");
        for (dir, reason) in [
            (home.clone(), "homeDir"),
            (home.parent().unwrap().to_path_buf(), "homeDir"),
            (Path::new("/").to_path_buf(), "filesystemRoot"),
        ] {
            ctx.project_path = dir.to_string_lossy().into_owned();
            for dialect in [&KIMI, &GROK, &CURSOR] {
                assert_eq!(
                    project_file_allowed(&ctx, dialect, &dir),
                    Err(reason),
                    "{}",
                    dir.display()
                );
            }
        }
    }

    #[test]
    fn registered_launch_root_is_allowed_and_other_dirs_are_not() {
        let temp = tempfile::tempdir().unwrap();
        let project = temp.path().join("proj");
        let other = temp.path().join("other");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        let mut ctx = crate::tests_support::bare_context(temp.path());
        ctx.project_path = project.to_string_lossy().into_owned();
        assert_eq!(project_file_allowed(&ctx, &GROK, &project), Ok(()));
        // 不是启动目录
        assert_eq!(
            project_file_allowed(&ctx, &GROK, &other),
            Err("launchDirMismatch")
        );
        // 是启动目录但没登记
        ctx.adapter_options.insert(
            crate::LAUNCH_CWD_OPTION.to_string(),
            json!(other.to_string_lossy()),
        );
        assert_eq!(
            project_file_allowed(&ctx, &GROK, &other),
            Err("launchDirNotRegistered")
        );
        // Cursor 钉死项目路径：只看项目是否登记
        assert_eq!(project_file_allowed(&ctx, &CURSOR, &project), Ok(()));
    }
}
