//! discovery 组（docs/124）：读取用户**已有的** Skills 与 MCP。
//!
//! 每个 adapter 声明三件事，core 只负责扫描、汇总和去重，不认 CLI：
//! - [`crate::CliToolAdapter::user_skills_dir`]：用户级技能目录；
//! - [`crate::CliToolAdapter::project_skill_roots`]：原生读取的项目级技能目录；
//! - [`crate::CliToolAdapter::user_mcp_config`]：用户级 MCP 配置的位置与解析。
//!
//! 约定：默认都是「没有 / 不支持」；目录尊重该 CLI 自己的主目录变量；全部**只读**，绝不写用户文件；
//! 没核实过的路径和字段不写。各家依据记在各自 adapter 的实现旁边。
//!
//! `user_skills_dir` 与 `global_skills_dir` 分开：后者还决定技能投递模式和卸载清理范围，
//! 多声明一个「只读来源」不应该改变那两件事。

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use serde::Serialize;
use serde_json::Value;

use crate::{CliToolRegistry, SkillMount};

/// 内置 adapter 的共享只读注册表，供没有注入 registry 的服务查声明用。
pub fn builtin_registry() -> &'static CliToolRegistry {
    static REGISTRY: LazyLock<CliToolRegistry> =
        LazyLock::new(CliToolRegistry::with_builtin_adapters);
    &REGISTRY
}

// ---------------------------------------------------------------------------
// 目录
// ---------------------------------------------------------------------------

/// 主目录变量：设了且非空才算。
pub(crate) fn env_dir(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

/// `$<env>`，没设时 `~/<default>`。
pub(crate) fn env_or_home(env: &str, default: &str) -> Option<PathBuf> {
    env_dir(env).or_else(|| dirs::home_dir().map(|home| home.join(default)))
}

/// `$XDG_CONFIG_HOME/<app>`，没设时 `~/.config/<app>`。
pub(crate) fn xdg_config_dir(app: &str) -> Option<PathBuf> {
    env_or_home("XDG_CONFIG_HOME", ".config").map(|root| root.join(app))
}

// ---------------------------------------------------------------------------
// 项目级技能目录
// ---------------------------------------------------------------------------

/// 一个项目级技能目录，以及原生读取它的 CLI。
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ProjectSkillRoot {
    /// 相对项目，正斜杠：`.claude/skills`
    pub root: &'static str,
    /// 原生扫描它的 CLI id
    pub consumers: Vec<String>,
    /// 用户没有偏好时推荐的目录
    pub recommended: bool,
}

/// 推荐目录：`.agents/skills` 是跨厂商约定（agentskills.io），除 Claude Code 外的 CLI 都读；
/// Claude Code 只读 `.claude/skills`。
const RECOMMENDED_ROOTS: [&str; 2] = [".agents/skills", ".claude/skills"];

/// 界面上的排列顺序，只影响显示。没列在这里的目录 / CLI 按注册顺序排在最后，
/// 所以新 CLI 只要在自己的 adapter 里声明就会出现。
const ROOT_ORDER: &[&str] = &[
    ".agents/skills",
    ".claude/skills",
    ".cursor/skills",
    ".codex/skills",
    ".gemini/skills",
    ".opencode/skills",
    ".grok/skills",
    ".pi/skills",
    ".omp/skills",
    ".jcode/skills",
    ".kimi-code/skills",
    ".freehand/skills",
];
const CONSUMER_ORDER: &[&str] = &[
    "claude",
    "codex",
    "cursor",
    "opencode",
    "pi",
    "omp",
    "jcode",
    "kimi",
    "gemini",
    "antigravity",
    "freehand",
];

fn display_rank(order: &[&str], value: &str) -> usize {
    order
        .iter()
        .position(|item| *item == value)
        .unwrap_or(usize::MAX)
}

// ---------------------------------------------------------------------------
// 用户级 MCP
// ---------------------------------------------------------------------------

/// 用户自己配置的一条 MCP，已从各家方言归一。
#[derive(Clone, PartialEq, Eq)]
pub struct UserMcpServer {
    pub name: String,
    /// `stdio` / `http` / `sse`
    pub transport: String,
    pub command: Option<String>,
    pub args: Vec<String>,
    pub url: Option<String>,
    pub env: BTreeMap<String, String>,
    pub headers: BTreeMap<String, String>,
}

/// 手写 Debug：环境变量与请求头里常有密钥，args / url 也可能带，一律不进日志。
impl std::fmt::Debug for UserMcpServer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UserMcpServer")
            .field("name", &self.name)
            .field("transport", &self.transport)
            .field("env_keys", &self.env.keys().collect::<Vec<_>>())
            .field("header_keys", &self.headers.keys().collect::<Vec<_>>())
            .finish_non_exhaustive()
    }
}

pub type UserMcpParser = fn(&str) -> Result<Vec<UserMcpServer>, String>;

/// 某个 CLI 的用户级 MCP 配置：在哪、怎么读。
pub struct UserMcpConfig {
    /// 按优先级从低到高；同名条目后面的覆盖前面的。文件可以不存在。
    pub paths: Vec<PathBuf>,
    pub parse: UserMcpParser,
    /// 文件里由 CC-Panes 自己写进去的条目，不算用户的。
    pub managed: BTreeSet<String>,
}

impl UserMcpConfig {
    pub(crate) fn new(paths: Vec<PathBuf>, parse: UserMcpParser) -> Self {
        Self {
            paths,
            parse,
            managed: BTreeSet::new(),
        }
    }

    /// 单文件配置；定位不到主目录时 None。
    pub(crate) fn at(path: Option<PathBuf>, parse: UserMcpParser) -> Option<Self> {
        path.map(|path| Self::new(vec![path], parse))
    }

    /// 读出用户自己的条目。文件不存在算空；某个文件读不了或解析失败只跳过它，
    /// 原因放进第二个返回值（不含文件内容）。
    pub fn read(&self) -> (Vec<UserMcpServer>, Vec<String>) {
        let mut servers: Vec<UserMcpServer> = Vec::new();
        let mut errors = Vec::new();
        for path in &self.paths {
            let content = match std::fs::read_to_string(path) {
                Ok(content) => content,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => {
                    errors.push(format!("Failed to read {}: {}", path.display(), error));
                    continue;
                }
            };
            match (self.parse)(&content) {
                Ok(parsed) => {
                    for server in parsed {
                        if self.managed.contains(&server.name) {
                            continue;
                        }
                        servers.retain(|existing| existing.name != server.name);
                        servers.push(server);
                    }
                }
                Err(error) => {
                    errors.push(format!("Failed to parse {}: {}", path.display(), error));
                }
            }
        }
        (servers, errors)
    }
}

pub(crate) enum UserMcpFormat {
    /// JSON，容忍注释与末尾逗号
    Json,
    Toml,
}

/// 条目形态的差异。`command`（字符串或数组）、`args`、`env` / `environment` 各家一致，不列。
pub(crate) struct UserMcpDialect {
    pub format: UserMcpFormat,
    /// server 表的顶层键；命中第一个就用它
    pub servers_keys: &'static [&'static str],
    /// 远程地址键按优先级排列；第二项是条目没写 `type` / `transport` 时的传输
    pub url_keys: &'static [(&'static str, &'static str)],
    pub header_keys: &'static [&'static str],
}

/// Claude 同形：`{"mcpServers": {<name>: {command,args,env} | {type,url,headers}}}`。
pub(crate) const CLAUDE_SHAPE: UserMcpDialect = UserMcpDialect {
    format: UserMcpFormat::Json,
    servers_keys: &["mcpServers"],
    url_keys: &[("url", "http")],
    header_keys: &["headers"],
};

pub(crate) fn parse_claude_shape(content: &str) -> Result<Vec<UserMcpServer>, String> {
    parse_user_mcp(content, &CLAUDE_SHAPE)
}

pub(crate) fn parse_user_mcp(
    content: &str,
    dialect: &UserMcpDialect,
) -> Result<Vec<UserMcpServer>, String> {
    let root = match dialect.format {
        UserMcpFormat::Json => parse_json(content)?,
        // `message()` 不带源码片段：Display 会把出错的那一行（可能有密钥）写进日志
        UserMcpFormat::Toml => {
            toml::from_str::<Value>(content).map_err(|error| error.message().to_string())?
        }
    };
    Ok(dialect
        .servers_keys
        .iter()
        .find_map(|key| root.get(*key).and_then(Value::as_object))
        .map(|servers| {
            servers
                .iter()
                .filter(|(_, entry)| entry.is_object())
                .map(|(name, entry)| parse_entry(name, entry, dialect))
                .collect()
        })
        .unwrap_or_default())
}

pub(crate) fn parse_json(content: &str) -> Result<Value, String> {
    // 全空文件：几家 CLI 都当作「还没有配置」
    if content.trim().is_empty() {
        return Ok(Value::Null);
    }
    // ~/.claude.json 可能有几 MB，先按严格 JSON 解析，失败才走去注释的慢路径
    serde_json::from_str(content).or_else(|error| {
        crate::opencode_isolation::parse_jsonc(content).ok_or_else(|| error.to_string())
    })
}

pub(crate) fn parse_entry(name: &str, entry: &Value, dialect: &UserMcpDialect) -> UserMcpServer {
    let text = |key: &str| entry.get(key).and_then(Value::as_str);
    let strings = |value: Option<&Value>| -> Vec<String> {
        value
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| item.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default()
    };

    // `command` 可以是字符串，也可以是「程序 + 参数」数组（OpenCode、fx）
    let mut command = text("command").map(str::to_string);
    let mut args = strings(entry.get("command"));
    if !args.is_empty() {
        command = Some(args.remove(0));
    }
    args.extend(strings(entry.get("args")));

    let url = dialect
        .url_keys
        .iter()
        .find_map(|(key, transport)| text(key).map(|url| (url.to_string(), *transport)));
    let declared = text("type").or_else(|| text("transport"));
    let transport = match (&url, declared) {
        (None, _) => "stdio",
        (Some(_), Some("sse")) => "sse",
        // `http` / `streamable-http` / `streamable_http` 都是 Streamable HTTP
        (Some(_), Some(kind)) if kind.to_ascii_lowercase().contains("http") => "http",
        (Some((_, default)), _) => default,
    };
    UserMcpServer {
        name: name.to_string(),
        transport: transport.to_string(),
        command,
        args,
        url: url.map(|(url, _)| url),
        env: string_map(entry, &["env", "environment"]),
        headers: string_map(entry, dialect.header_keys),
    }
}

fn string_map(entry: &Value, keys: &[&str]) -> BTreeMap<String, String> {
    keys.iter()
        .find_map(|key| entry.get(*key).and_then(Value::as_object))
        .map(|map| {
            map.iter()
                .filter_map(|(key, value)| Some((key.clone(), value.as_str()?.to_string())))
                .collect()
        })
        .unwrap_or_default()
}

// ---------------------------------------------------------------------------
// 汇总
// ---------------------------------------------------------------------------

impl CliToolRegistry {
    fn ids(&self) -> impl Iterator<Item = &str> {
        self.list_tools().into_iter().map(|info| info.id.as_str())
    }

    /// 各 CLI 的用户级技能目录（注册顺序，没声明的不出现；目录不一定存在）。
    pub fn user_skills_dirs(&self) -> Vec<(String, PathBuf)> {
        self.ids()
            .filter_map(|id| Some((id.to_string(), self.get(id)?.user_skills_dir()?)))
            .collect()
    }

    /// 按目录反向汇总：每个项目级技能目录有哪些 CLI 原生读取。
    pub fn project_skill_roots(&self) -> Vec<ProjectSkillRoot> {
        let mut roots: Vec<ProjectSkillRoot> = Vec::new();
        for id in self.ids() {
            let declared = self.get(id).map(|adapter| adapter.project_skill_roots());
            for root in declared.unwrap_or_default() {
                match roots.iter_mut().find(|item| item.root == *root) {
                    Some(item) => item.consumers.push(id.to_string()),
                    None => roots.push(ProjectSkillRoot {
                        root,
                        consumers: vec![id.to_string()],
                        recommended: RECOMMENDED_ROOTS.contains(root),
                    }),
                }
            }
        }
        for root in &mut roots {
            root.consumers
                .sort_by_key(|id| display_rank(CONSUMER_ORDER, id));
        }
        roots.sort_by_key(|root| display_rank(ROOT_ORDER, root.root));
        roots
    }

    /// 本机启动时会真正收到 `skill_mount_paths`（内置 / 工作空间 / 资源库技能目录）的 CLI，注册顺序。
    pub fn skill_mount_consumers(&self) -> Vec<String> {
        self.ids()
            .filter(|id| self.injection_profile(id).skills.mount != SkillMount::None)
            .map(str::to_string)
            .collect()
    }

    /// 各 CLI 的用户级 MCP 配置，以及不支持读取的 CLI（调用方记日志，不静默忽略）。
    /// `data_dir` 是 CC-Panes 数据目录，用来认出我们自己写进用户文件的条目。
    pub fn user_mcp_configs(&self, data_dir: &Path) -> (Vec<(String, UserMcpConfig)>, Vec<String>) {
        let mut configs = Vec::new();
        let mut unsupported = Vec::new();
        for id in self.ids() {
            match self
                .get(id)
                .and_then(|adapter| adapter.user_mcp_config(data_dir))
            {
                Some(config) => configs.push((id.to_string(), config)),
                None => unsupported.push(id.to_string()),
            }
        }
        (configs, unsupported)
    }
}
