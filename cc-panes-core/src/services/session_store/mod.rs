//! 各 CLI 落盘会话数据的读取（docs/124 的 `sessions` 组）。
//!
//! 一个 CLI 一个 [`SessionStore`]，按能力分组声明：索引、用量、上下文占用、费用、对话记录、列表。
//! 通用服务只按 id 取能力，不认识任何一家的目录与格式。没声明的能力返回 [`Unsupported`]，
//! 不猜文件格式。hook 载荷的解读归 `cc-cli-adapters` 的 `hook_turn_info`，不在这里。
//!
//! 同一个 CLI 的「根目录」按用途分开声明：索引、用量、上下文占用历来各有各的环境变量与
//! 优先级规则，合并会改变现有行为。

mod claude;
mod codex;
mod gemini_grok;
mod jsonl;
mod listing_only;
mod opencode;
mod pi;

pub(crate) use claude::claude_project_roots;
pub(crate) use jsonl::collect_jsonl_files;
pub(crate) use jsonl::collect_jsonl_files_limited;

use crate::models::{
    ParsedSessionTranscript, RateLimitSnapshot, SessionUsageScan, TranscriptMessage,
};
use crate::services::session_cost::RecordedCall;
use std::collections::HashMap;
use std::fmt;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Capability {
    Index,
    Usage,
    Context,
    Cost,
    Transcript,
    List,
}

/// 这个 CLI 没有声明这项能力（或根本不认识这个 CLI）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unsupported {
    pub cli: String,
    pub capability: Capability,
}

impl fmt::Display for Unsupported {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?} is not supported for {}", self.capability, self.cli)
    }
}

impl std::error::Error for Unsupported {}

pub(crate) type Support<T> = Result<T, Unsupported>;

/// 一个 CLI 的会话数据。默认每项能力都是「不支持」。
pub(crate) trait SessionStore: Send + Sync {
    fn cli(&self) -> &'static str;

    fn index(&self) -> Support<&dyn IndexSource> {
        Err(self.unsupported(Capability::Index))
    }
    fn usage(&self) -> Support<&dyn UsageSource> {
        Err(self.unsupported(Capability::Usage))
    }
    fn context(&self) -> Support<&dyn ContextSource> {
        Err(self.unsupported(Capability::Context))
    }
    fn cost(&self) -> Support<&dyn CostSource> {
        Err(self.unsupported(Capability::Cost))
    }
    fn transcript(&self) -> Support<&dyn TranscriptSource> {
        Err(self.unsupported(Capability::Transcript))
    }
    fn list(&self) -> Support<&dyn ListSource> {
        Err(self.unsupported(Capability::List))
    }

    fn unsupported(&self, capability: Capability) -> Unsupported {
        Unsupported {
            cli: self.cli().to_string(),
            capability,
        }
    }
}

/// 会话索引：扫描根 + 整文件解析。
pub(crate) trait IndexSource: Send + Sync {
    /// 本机默认根。
    fn local_root(&self, home: &Path) -> PathBuf;
    /// WSL 里的根；`None` = 不索引该 CLI 的 WSL 会话。
    fn wsl_root(&self, _distro: &str, _user: &str) -> Option<PathBuf> {
        None
    }
    /// 当前进程环境变量另外指定的根（默认根已经考虑过的不用再报）。
    fn env_root(&self) -> Option<PathBuf> {
        None
    }
    /// 登录账号目录下的转录根；`None` = 不接受账号目录与 hook 学到的额外根。
    fn account_root(&self, _account_dir: &Path) -> Option<PathBuf> {
        None
    }
    /// 由一条转录文件路径反推它的扫描根；不是自己的文件返回 `None`。
    fn root_of_transcript(&self, _path: &Path) -> Option<PathBuf> {
        None
    }
    fn parse(&self, path: &Path) -> Result<ParsedSessionTranscript, String>;
    /// 转录之外单独存放的会话名：会话 id → 名字。
    fn titles(&self, _root: &Path) -> HashMap<String, String> {
        HashMap::new()
    }
    /// 没有 hook 上报会话 id，要靠会话文件反过来绑定启动记录。
    fn binds_launch_by_file(&self) -> bool {
        false
    }
}

/// 历史用量统计：每个文件整读一遍。
pub(crate) trait UsageSource: Send + Sync {
    /// 统计行里的 CLI 名。已入库，不能改。
    fn label(&self) -> &'static str;
    fn roots(&self, home: &Path, use_env: bool) -> Vec<PathBuf>;
    /// 旧版本用过的目录，排在所有 CLI 的 [`UsageSource::roots`] 之后扫。
    fn legacy_roots(&self, _home: &Path) -> Vec<PathBuf> {
        Vec::new()
    }
    fn account_roots(&self, _account_dir: &Path) -> Vec<PathBuf> {
        Vec::new()
    }
    fn collect_files(&self, root: &Path) -> Vec<PathBuf> {
        jsonl::collect_jsonl_files(root)
    }
    fn scan(&self, path: &Path) -> Result<SessionUsageScan, String>;
    /// 文件对应的会话 id，用来归属工作空间；`None` = 记到全局。
    fn session_id(&self, _path: &Path) -> Option<String> {
        None
    }
}

#[derive(Debug, Clone)]
pub(crate) struct ContextObservation {
    pub used_tokens: u64,
    pub window_tokens: Option<u64>,
    pub window_diagnostic: Option<String>,
    pub model: Option<String>,
}

/// 正在运行的会话的上下文占用：按会话 id 找文件，从上次的偏移接着读。
pub(crate) trait ContextSource: Send + Sync {
    /// 本机查找顺序；`provider_config_dir` 给出这次启动所用供应商的配置目录，
    /// 要读供应商配置文件，用得上的 CLI 才调用。
    fn local_roots(
        &self,
        home: &Path,
        provider_config_dir: &dyn Fn() -> Option<PathBuf>,
    ) -> Vec<PathBuf>;
    fn wsl_root(&self, wsl_home: &Path) -> PathBuf;
    fn is_session_file(&self, path: &Path, session_id: &str) -> bool;
    /// 返回偏移之后最新的一条观测，以及已完整读到的字节偏移。
    fn read_latest(
        &self,
        path: &Path,
        from_offset: u64,
    ) -> Result<(Option<ContextObservation>, u64), String>;
    /// 快照里的 `usageSource`；窗口取自记录本身时也用作 `windowSource`。
    fn source_tag(&self) -> &'static str;
    /// CLI 自己计算百分比时从已用与窗口里扣掉的固定开销。
    fn baseline_tokens(&self) -> u64 {
        0
    }
    /// 记录和供应商都没给窗口时的兜底值。
    fn default_window_tokens(&self) -> Option<u64> {
        None
    }
}

/// 单个会话的累计费用。
pub(crate) trait CostSource: Send + Sync {
    /// 也要计入这个会话的附属文件（子 agent 记录）。
    fn side_files(&self, _main: &Path) -> Vec<PathBuf> {
        Vec::new()
    }
    /// 一本账一个解码器；账本重算时换新的。
    fn decoder(&self) -> Box<dyn CostDecoder>;
}

/// 逐行解码计费调用。只喂新增的完整行，所以跨行状态由解码器自己保存。
pub(crate) trait CostDecoder: Send + fmt::Debug {
    /// 返回 `(调用键, 调用)`：同键后到的覆盖先到的。
    fn decode(&mut self, line: &str, path: &Path, offset: u64) -> Option<(String, RecordedCall)>;
    fn rate_limits(&self) -> Option<&RateLimitSnapshot> {
        None
    }
}

pub(crate) type LineDecoder = fn(&str, usize) -> Vec<TranscriptMessage>;

/// 只读对话记录。`session_id` 会拼进文件路径，这里不校验：来自外部输入的 id 由调用方先校验。
pub(crate) trait TranscriptSource: Send + Sync {
    fn find_file(&self, session_id: &str, cwd: Option<&str>) -> Option<PathBuf>;
    fn read(&self, path: &Path) -> Result<Vec<TranscriptMessage>, String>;
    /// 能只凭一行解码时给出，用于只读文件尾部的场景（最后一条回复）。
    fn line_decoder(&self) -> Option<LineDecoder> {
        None
    }
    fn invalid_id_message(&self) -> &'static str {
        "invalid session id"
    }
    fn not_found_message(&self, session_id: &str) -> String;
}

/// 历史会话列表里的一条。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredSession {
    pub id: String,
    pub project_path: String,
    pub modified_at: u64,
    pub description: String,
}

#[derive(Debug, Clone, Copy)]
pub struct ListQuery<'a> {
    pub project_path: Option<&'a str>,
    pub limit: usize,
    pub wsl: bool,
    pub wsl_distro: Option<&'a str>,
}

/// 列表接口怎么处理 WSL 会话。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WslListing {
    /// 不区分运行时，总是返回本机会话。
    Ignored,
    /// 请求 WSL 会话时返回这条错误。
    Unsupported(&'static str),
    Supported,
}

pub(crate) trait ListSource: Send + Sync {
    fn wsl(&self) -> WslListing;
    /// `query.wsl` 只在 [`WslListing::Supported`] 时为真。
    fn list(&self, query: &ListQuery<'_>) -> Result<Vec<StoredSession>, String>;
}

/// 顺序即用量扫描、索引扫描的顺序。
static STORES: [&dyn SessionStore; 9] = [
    &claude::ClaudeStore,
    &codex::CodexStore,
    &pi::PI,
    &pi::OMP,
    &gemini_grok::GeminiStore,
    &opencode::OpenCodeStore,
    &gemini_grok::GrokStore,
    &listing_only::CursorStore,
    &listing_only::FreehandStore,
];

pub(crate) fn stores() -> impl Iterator<Item = &'static dyn SessionStore> {
    STORES.iter().copied()
}

fn store(cli: &str, capability: Capability) -> Support<&'static dyn SessionStore> {
    stores()
        .find(|store| store.cli() == cli)
        .ok_or_else(|| Unsupported {
            cli: cli.to_string(),
            capability,
        })
}

pub(crate) fn index_source(cli: &str) -> Support<&'static dyn IndexSource> {
    store(cli, Capability::Index)?.index()
}

pub(crate) fn usage_source(cli: &str) -> Support<&'static dyn UsageSource> {
    store(cli, Capability::Usage)?.usage()
}

pub(crate) fn context_source(cli: &str) -> Support<&'static dyn ContextSource> {
    store(cli, Capability::Context)?.context()
}

pub(crate) fn cost_source(cli: &str) -> Support<&'static dyn CostSource> {
    store(cli, Capability::Cost)?.cost()
}

pub(crate) fn transcript_source(cli: &str) -> Support<&'static dyn TranscriptSource> {
    store(cli, Capability::Transcript)?.transcript()
}

/// 这个 CLI 的列表接口怎么处理 WSL。
pub fn wsl_listing(cli: &str) -> Result<WslListing, Unsupported> {
    Ok(store(cli, Capability::List)?.list()?.wsl())
}

/// 列出某个 CLI 的历史会话。
pub fn list_sessions(
    cli: &str,
    query: ListQuery<'_>,
) -> Result<Result<Vec<StoredSession>, String>, Unsupported> {
    let source = store(cli, Capability::List)?.list()?;
    Ok(match (source.wsl(), query.wsl) {
        (WslListing::Unsupported(message), true) => Err(message.to_string()),
        (WslListing::Ignored, true) => source.list(&ListQuery {
            wsl: false,
            ..query
        }),
        _ => source.list(&query),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 支持范围是对外承诺：增减能力必须改这张表。
    #[test]
    fn support_matrix() {
        let matrix: Vec<(&str, String)> = stores()
            .map(|store| {
                let flags = [
                    ('i', store.index().is_ok()),
                    ('u', store.usage().is_ok()),
                    ('c', store.context().is_ok()),
                    ('$', store.cost().is_ok()),
                    ('t', store.transcript().is_ok()),
                    ('l', store.list().is_ok()),
                ];
                let supported = flags.iter().filter(|(_, ok)| *ok).map(|(c, _)| *c);
                (store.cli(), supported.collect())
            })
            .collect();
        let expected = [
            ("claude", "iuc$tl"),
            ("codex", "iuc$tl"),
            ("pi", "iuc"),
            ("omp", "iuc"),
            ("gemini", "u"),
            ("opencode", "ul"),
            ("grok", "ut"),
            ("cursor", "l"),
            ("freehand", "l"),
        ];
        assert_eq!(
            matrix,
            expected
                .map(|(cli, flags)| (cli, flags.to_string()))
                .to_vec()
        );
    }

    #[test]
    fn missing_capabilities_say_so() {
        let error = index_source("gemini").err().expect("gemini has no index");
        assert_eq!(error.capability, Capability::Index);
        assert_eq!(error.cli, "gemini");
        assert!(cost_source("pi").is_err());
        assert!(transcript_source("some-new-cli").is_err());
    }

    /// 索引查询接口接受的 `cliFilter` 必须与有索引能力的 CLI 一致。
    #[test]
    fn index_filter_accepts_exactly_the_indexed_clis() {
        for store in stores() {
            let request: crate::models::SessionIndexListParams =
                serde_json::from_value(serde_json::json!({
                    "scope": "all",
                    "cliFilter": store.cli(),
                }))
                .unwrap();
            assert_eq!(
                request.into_query().is_ok(),
                store.index().is_ok(),
                "{}",
                store.cli()
            );
        }
    }
}
