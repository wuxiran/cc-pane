//! docs/124 的 **sessions 组**：一个 CLI 的会话在哪、怎么列、怎么读、用量多少、登录了没有，
//! 只在它自己的 [`CliSessionStore`] 实现里写一份。
//!
//! 功能代码（用量统计、会话索引、对话视图……）按 CLI id 取 [`store`]，再取要用的能力；
//! 能力取不到（`None`）就是「这个 CLI 不支持」，由功能代码按自己的方式说出来，不在外面认 CLI。
//! 会话目录规则见 [`roots`]。解析器仍在各 `*_session_service.rs` 里，这里只做转接。

mod antigravity;
mod claude;
mod codex;
#[cfg(test)]
mod coverage_tests;
mod cursor;
mod files;
mod freehand;
mod gemini;
mod grok;
pub mod last_prompt;
mod opencode;
mod pi;
mod roots;
#[cfg(test)]
mod tests;

pub(crate) use files::{collect_jsonl_files, collect_jsonl_files_limited};
pub(crate) use roots::{listed_roots, same_dir, session_roots, RootContext, RootPurpose};

use crate::models::{
    ParsedSessionTranscript, RateLimitSnapshot, SessionUsageScan, TranscriptMessage,
};
use crate::services::login_account::{
    KeychainProbe, LoginAccountStatus, LoginCliLayout, SessionScanRoot,
};
use crate::services::session_cost::CostLedger;
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// 一个 CLI 的会话知识。默认值一律是「不支持」。
pub(crate) trait CliSessionStore: Sync {
    /// 启动记录 / 登录账号里用的 CLI id。
    fn id(&self) -> &'static str;

    /// 用户主目录下的默认会话位置。WSL 的主目录也用它，所以这里不看环境变量。
    fn home_roots(&self, _home: &Path) -> Vec<PathBuf> {
        Vec::new()
    }

    /// 配置目录变量（`CLAUDE_CONFIG_DIR` 等）指向 `dir` 时的会话位置，登录账号目录同理。
    fn dir_roots(&self, _dir: &Path) -> Vec<PathBuf> {
        Vec::new()
    }

    /// 按用途给出全部根，调用方经 [`session_roots`] 取（它负责去重）。
    fn roots(&self, ctx: &RootContext, _purpose: RootPurpose) -> Vec<SessionScanRoot> {
        let mut roots = ctx.home_roots(|home| self.home_roots(home));
        roots.extend(ctx.account_roots(self.id(), |dir| self.dir_roots(dir)));
        roots
    }

    /// 环境变量把配置目录改到别处时，除默认目录外还要计入用量的会话根。
    /// 与其他用量根是同一个真实目录时返回 `None`。目录内的相对路径必须能认出同一个会话。
    fn relocated_usage_root(&self, _ctx: &RootContext) -> Option<PathBuf> {
        None
    }

    /// 只剩历史记录、仍要计入用量的旧目录。排在所有 CLI 的现行目录之后扫。
    fn legacy_usage_roots(&self, _home: &Path) -> Vec<PathBuf> {
        Vec::new()
    }

    /// 历史会话列表。
    fn lister(&self) -> Option<&dyn SessionLister> {
        None
    }
    /// 会话索引。
    fn index_reader(&self) -> Option<&dyn IndexReader> {
        None
    }
    /// 对话记录。
    fn transcript_reader(&self) -> Option<&dyn TranscriptReader> {
        None
    }
    /// 当前上下文用量。
    fn context_reader(&self) -> Option<&dyn ContextReader> {
        None
    }
    /// 单个会话的费用与订阅额度。
    fn cost_reader(&self) -> Option<&dyn CostReader> {
        None
    }
    /// 用量统计（按天聚合）。
    fn usage_scanner(&self) -> Option<&dyn UsageScanner> {
        None
    }

    /// 反查某次启动产生的会话 id。不支持时为 `None`。
    fn detect_launch(&self, _probe: &LaunchProbe) -> Result<Option<String>, String> {
        Ok(None)
    }

    /// 用户最后说的一句话。不支持时为 `None`。
    fn last_prompt(&self, _query: &LastPromptQuery) -> Result<Option<String>, String> {
        Ok(None)
    }

    fn login_status(&self, _probe: &LoginProbe) -> LoginAccountStatus {
        LoginAccountStatus::unknown("unsupported_cli")
    }
}

/// 顺序只影响扫描先后。
static STORES: &[&dyn CliSessionStore] = &[
    &claude::ClaudeSessions,
    &codex::CodexSessions,
    &pi::PI,
    &pi::OMP,
    &gemini::GeminiSessions,
    &opencode::OpenCodeSessions,
    &grok::GrokSessions,
    &cursor::CursorSessions,
    &freehand::FreehandSessions,
    &antigravity::AntigravitySessions,
];

pub(crate) fn stores() -> impl Iterator<Item = &'static dyn CliSessionStore> {
    STORES.iter().copied()
}

/// 没有登记的 CLI（kimi、jcode 等，以及纯终端）返回 `None`。
pub(crate) fn store(cli_tool: &str) -> Option<&'static dyn CliSessionStore> {
    stores().find(|store| store.id() == cli_tool)
}

/// 主目录下的默认会话位置，不看环境变量与登录账号。
pub fn default_session_roots(cli_tool: &str, home: &Path) -> Vec<PathBuf> {
    store(cli_tool)
        .map(|store| store.home_roots(home))
        .unwrap_or_default()
}

// ── 历史会话列表 ────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListRuntime<'a> {
    Local,
    Wsl { distro: Option<&'a str> },
}

#[derive(Debug, Clone, Copy)]
pub struct SessionListQuery<'a> {
    /// `None` = 所有项目。
    pub project_path: Option<&'a str>,
    pub limit: usize,
    pub runtime: ListRuntime<'a>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionListItem {
    pub id: String,
    pub project_path: String,
    pub modified_at: u64,
    pub description: String,
}

/// 列表条目要不要带运行环境字段。各 CLI 接入时间不同，返回的字段并不一致，这里照原样声明。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ListedRuntimeFields {
    pub runtime_kind: bool,
    pub wsl_distro: bool,
}

pub trait SessionLister: Sync {
    fn runtime_fields(&self) -> ListedRuntimeFields {
        ListedRuntimeFields {
            runtime_kind: true,
            wsl_distro: true,
        }
    }
    fn list(&self, query: &SessionListQuery) -> Result<Vec<SessionListItem>, String>;
}

/// 取某个 CLI 的历史会话列表能力；`None` = 不支持。
pub fn session_lister(cli_tool: &str) -> Option<&'static dyn SessionLister> {
    store(cli_tool)?.lister()
}

/// 各读取器的会话结构字段同名，统一成列表条目。
macro_rules! list_items {
    ($sessions:expr) => {
        $sessions.map(|sessions| {
            sessions
                .into_iter()
                .map(|session| $crate::services::cli_sessions::SessionListItem {
                    id: session.id,
                    project_path: session.project_path,
                    modified_at: session.modified_at,
                    description: session.description,
                })
                .collect()
        })
    };
}
use list_items;

// ── 会话索引 ────────────────────────────────────────────────────────

pub(crate) trait IndexReader: Sync {
    fn parse(&self, path: &Path) -> Result<ParsedSessionTranscript, String>;
    /// 会话根下的这个文件是不是一个能续接的会话（而不是子任务记录之类的附属文件）。
    fn is_session_file(&self, _root: &Path, _path: &Path) -> bool {
        true
    }
    /// 从 hook 上报的一条转录路径反推它所在的会话根；不是这个 CLI 的布局返回 `None`。
    fn root_of_transcript(&self, _path: &Path) -> Option<PathBuf> {
        None
    }
    /// 能不能在自己的目录规则之外，再接受 hook 学到的根。
    fn accepts_learned_roots(&self) -> bool {
        false
    }
    /// 会话文件之外另存的会话名（id → 名字）。
    fn thread_names(&self, _root: &Path) -> HashMap<String, String> {
        HashMap::new()
    }
    /// CLI 没有能报会话 id 的 hook，要靠会话文件头去认启动记录。
    fn binds_launch_from_file(&self) -> bool {
        false
    }
}

// ── 对话记录 ────────────────────────────────────────────────────────

pub(crate) trait TranscriptReader: Sync {
    /// 按会话 id 找记录文件。id 已校验过不含路径分隔符。
    fn locate(&self, ctx: &RootContext, session_id: &str, cwd: Option<&str>) -> Option<PathBuf>;
    fn read(&self, path: &Path) -> Result<Vec<TranscriptMessage>, String>;
    /// 解一行（只读记录尾部时用）。
    fn decode_line(&self, raw: &str, line_no: usize) -> Vec<TranscriptMessage>;
    /// 下面两句会显示给用户。
    fn invalid_id_message(&self) -> &'static str {
        "invalid session id"
    }
    fn not_found_message(&self, cli_tool: &str, session_id: &str) -> String {
        format!("no {cli_tool} transcript for session {session_id}")
    }
}

// ── 用量、费用与额度 ────────────────────────────────────────────────

#[derive(Debug, Clone)]
pub(crate) struct ContextObservation {
    pub used_tokens: u64,
    pub window_tokens: Option<u64>,
    pub window_diagnostic: Option<String>,
    pub model: Option<String>,
}

/// 上下文百分比怎么算。
#[derive(Debug, Clone, Copy)]
pub(crate) struct ContextPolicy {
    /// 快照里 `usageSource` 的值。
    pub source: &'static str,
    /// CLI 自己占用、不计入用户可用窗口的部分。
    pub reserved_tokens: u64,
    /// 哪里都查不到窗口大小时的兜底值；`None` = 显示未知。
    pub default_window: Option<u64>,
}

pub(crate) trait ContextReader: Sync {
    fn policy(&self) -> ContextPolicy;
    /// 从 `from_offset` 起读最后一次用量，返回读到的字节位置。
    fn read_latest(
        &self,
        path: &Path,
        from_offset: u64,
    ) -> Result<(Option<ContextObservation>, u64), String>;
    fn is_session_file(&self, path: &Path, session_id: &str) -> bool;
}

pub(crate) trait CostReader: Sync {
    /// 便宜的预筛：不含用量的行不解析 JSON。
    fn is_relevant(&self, line: &str) -> bool;
    fn ingest(&self, ledger: &mut CostLedger, line: &Value, path: &Path, offset: u64);
    /// 这一行带的订阅额度。只解析 CLI 自己写进记录的数字，没写就是不支持。
    fn rate_limits(&self, _line: &Value) -> Option<RateLimitSnapshot> {
        None
    }
    /// 要一起计费的附属记录（子 agent）。
    fn side_files(&self, _main: &Path) -> Vec<PathBuf> {
        Vec::new()
    }
}

pub(crate) trait UsageScanner: Sync {
    /// 用量表里的 `cli_tool` 值。已落库，不能改。
    fn label(&self) -> &'static str;
    fn files(&self, root: &Path) -> Vec<PathBuf> {
        collect_jsonl_files(root)
    }
    fn scan(&self, path: &Path) -> Result<SessionUsageScan, String>;
    /// 各会话根里相对路径相同的文件是同一个会话的副本（可能各自续写），能合成一次扫描。
    /// `None` = 每个文件各算各的。
    fn copies(&self) -> Option<&dyn SessionCopies> {
        None
    }
    /// 文件对应的会话 id，用来归到工作空间；`None` 归到全局。
    fn session_id(&self, _path: &Path) -> Option<String> {
        None
    }
}

pub(crate) trait SessionCopies: Sync {
    /// 每条消息只算一次。
    fn scan(&self, copies: &[PathBuf]) -> Result<SessionUsageScan, String>;
}

fn file_stem(path: &Path) -> Option<String> {
    path.file_stem()
        .map(|value| value.to_string_lossy().to_string())
}

// ── 启动反查、最后提示、登录状态 ────────────────────────────────────

#[derive(Debug, Clone, Copy)]
pub struct LaunchProbe<'a> {
    pub project_path: &'a str,
    pub workspace_path: Option<&'a str>,
    pub runtime_kind: &'a str,
    pub wsl_distro: Option<&'a str>,
    /// 创建 PTY 之前的时刻（RFC 3339）。
    pub after_ts: &'a str,
}

/// 反查某次启动对应的会话 id；没找到或这个 CLI 不支持都是 `None`。
pub fn detect_launch_session(
    cli_tool: &str,
    probe: &LaunchProbe,
) -> Result<Option<String>, String> {
    store(cli_tool).map_or(Ok(None), |store| store.detect_launch(probe))
}

#[derive(Debug, Clone, Copy)]
pub struct LastPromptQuery<'a> {
    pub project_path: &'a str,
    pub session_id: &'a str,
    pub runtime_kind: Option<&'a str>,
    pub wsl_distro: Option<&'a str>,
}

/// 会话里用户最后说的一句话；没找到或这个 CLI 不支持都是 `None`。
pub fn extract_last_prompt(
    cli_tool: &str,
    query: &LastPromptQuery,
) -> Result<Option<String>, String> {
    store(cli_tool).map_or(Ok(None), |store| store.last_prompt(query))
}

pub(crate) struct LoginProbe<'a> {
    pub layout: &'a LoginCliLayout,
    /// 显式指定的目录；`None` = 默认登录。
    pub account_dir: Option<&'a Path>,
    /// 实际要看的目录（`account_dir` 或默认目录）。
    pub effective_dir: &'a Path,
    pub home: &'a Path,
    pub keychain: &'a dyn KeychainProbe,
}
