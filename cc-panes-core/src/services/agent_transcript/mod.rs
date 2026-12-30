//! 只读 agent transcript（Terminal|Chat 互切）。
//! Grok / Claude / Codex 都能读；对话视图是否开放由前端 TRANSCRIPT_SUPPORTED_CLI_TOOLS 决定。

pub(crate) mod claude_codex;
mod grok;
pub mod prompt_origin;

/// 逐行解码器：工作台 fallback 摘要只读记录尾部，直接按行解码（docs/118 §6.4）。
pub use claude_codex::{decode_claude_line, decode_codex_line};

pub use grok::{
    decode_grok_transcript_line, encode_uri_component, find_grok_chat_history_by_session_id,
    is_safe_grok_session_id, read_grok_transcript_messages, resolve_grok_chat_history_path_sync,
    resolve_grok_transcript_file_in, GROK_CHAT_HISTORY_FILE,
};

use crate::models::{
    AgentTranscriptErrorCode, ReadAgentTranscriptParams, ReadAgentTranscriptResult,
    DEFAULT_TRANSCRIPT_LIMIT, MAX_TRANSCRIPT_LIMIT,
};
use crate::services::cli_sessions::{store, RootContext, TranscriptReader};
use crate::services::session_index_roots::learned_roots;
use std::path::{Path, PathBuf};

/// 读取 agent 对话 transcript（不经 PTY）。错误以 result.errorCode 返回，不抛 IPC 失败，
/// 方便前端展示空态。
pub fn read_agent_transcript(params: ReadAgentTranscriptParams) -> ReadAgentTranscriptResult {
    let cli = params.cli_tool.trim().to_ascii_lowercase();
    let resume_id = params.resume_session_id.trim();
    if resume_id.is_empty() {
        return ReadAgentTranscriptResult::err(
            AgentTranscriptErrorCode::InvalidSessionId,
            "resumeSessionId is empty",
        );
    }
    if cli.is_empty() || cli == "none" {
        return ReadAgentTranscriptResult::err(
            AgentTranscriptErrorCode::UnsupportedCli,
            "shell sessions have no agent transcript",
        );
    }
    let Some(reader) = transcript_reader(&cli) else {
        return ReadAgentTranscriptResult::err(
            AgentTranscriptErrorCode::UnsupportedCli,
            format!("unsupported cliTool: {cli}"),
        );
    };
    if !is_safe_grok_session_id(resume_id) {
        return ReadAgentTranscriptResult::err(
            AgentTranscriptErrorCode::InvalidSessionId,
            reader.invalid_id_message(),
        );
    }
    let Some(path) = locate(reader, resume_id, params.cwd.as_deref()) else {
        return ReadAgentTranscriptResult::err(
            AgentTranscriptErrorCode::NotFound,
            reader.not_found_message(&cli, resume_id),
        );
    };
    let messages = match reader.read(&path) {
        Ok(messages) => messages,
        Err(e) => {
            return ReadAgentTranscriptResult::err(
                AgentTranscriptErrorCode::IoError,
                format!("failed to read {}: {e}", path.display()),
            );
        }
    };
    let limit = params
        .limit
        .unwrap_or(DEFAULT_TRANSCRIPT_LIMIT)
        .clamp(1, MAX_TRANSCRIPT_LIMIT) as usize;
    page_messages(
        messages,
        &path,
        limit,
        params.offset_from_end.unwrap_or(0) as usize,
        params.before_message_id.as_deref(),
    )
}

fn transcript_reader(cli: &str) -> Option<&'static dyn TranscriptReader> {
    store(cli)?.transcript_reader()
}

fn locate(reader: &dyn TranscriptReader, session_id: &str, cwd: Option<&str>) -> Option<PathBuf> {
    let cwd = cwd.map(str::trim).filter(|cwd| !cwd.is_empty());
    // 自定义启动程序会换掉配置目录，从进程环境和设置里看不出来，要靠 hook 学到的目录
    let ctx = RootContext::from_process_with_accounts().with_learned_roots(learned_roots());
    reader.locate(&ctx, session_id, cwd)
}

/// 只认「一个安全的 id + 已知目录」，文件路径绝不来自调用方。
pub fn native_transcript_file(cli: &str, session_id: &str) -> Option<PathBuf> {
    if !is_safe_grok_session_id(session_id) {
        return None;
    }
    locate(transcript_reader(cli)?, session_id, None)
}

/// 把会话的原始记录文件复制到用户选定的位置（「导出完整记录」）。
pub fn export_agent_transcript(
    cli_tool: &str,
    resume_session_id: &str,
    cwd: Option<&str>,
    destination: &Path,
) -> Result<u64, String> {
    let cli = cli_tool.trim().to_ascii_lowercase();
    let id = resume_session_id.trim();
    if !is_safe_grok_session_id(id) {
        return Err("invalid session id".to_string());
    }
    let reader = transcript_reader(&cli).ok_or_else(|| format!("unsupported cliTool: {cli}"))?;
    let source =
        locate(reader, id, cwd).ok_or_else(|| format!("no {cli} transcript for session {id}"))?;
    std::fs::copy(&source, destination).map_err(|e| {
        format!(
            "failed to copy {} to {}: {e}",
            source.display(),
            destination.display()
        )
    })
}

fn page_messages(
    messages: Vec<crate::models::TranscriptMessage>,
    path: &std::path::Path,
    limit: usize,
    offset_from_end: usize,
    before_message_id: Option<&str>,
) -> ReadAgentTranscriptResult {
    let total = messages.len();
    let end = if let Some(id) = before_message_id {
        let Some(index) = messages.iter().position(|message| message.id == id) else {
            return ReadAgentTranscriptResult::err(
                AgentTranscriptErrorCode::CursorExpired,
                "Conversation history changed; refresh before loading earlier messages",
            );
        };
        index
    } else {
        total.saturating_sub(offset_from_end)
    };
    let start = end.saturating_sub(limit);
    let window = messages[start..end].to_vec();
    let mut result = ReadAgentTranscriptResult::ok(
        window,
        path.display().to_string(),
        total as u64,
        start > 0 || end < total,
    );
    result.has_earlier = start > 0;
    result.next_before_message_id = if result.has_earlier {
        result.messages.first().map(|message| message.id.clone())
    } else {
        None
    };
    result
}

#[cfg(test)]
mod pagination_tests;
#[cfg(test)]
mod store_contract_tests;

#[cfg(test)]
mod tests;
