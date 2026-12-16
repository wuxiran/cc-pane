//! Safe, shared construction of public Codex desktop deep links.
//!
//! `prompt` fills the new-chat composer; it never submits or queues a task.
//! See https://learn.chatgpt.com/docs/app/commands#chats.

use std::path::Path;
use url::Url;

use crate::utils::{AppError, AppResult};

/// CC-Panes' own bound on desktop draft text, measured before URL encoding.
/// Longer task descriptions should be passed as a short summary and file path.
pub const MAX_DESKTOP_PROMPT_BYTES: usize = 8 * 1024;

/// Build only documented chat routes. Existing-thread links are navigation
/// only: reject a supplied prompt rather than silently discarding task text.
pub fn codex_chat_url(
    cwd: &str,
    thread_id: Option<&str>,
    prompt: Option<&str>,
) -> AppResult<String> {
    let prompt = prompt.filter(|text| !text.is_empty());
    if let Some(id) = thread_id {
        return existing_thread_url(id, prompt);
    }
    if prompt.is_some_and(|text| text.len() > MAX_DESKTOP_PROMPT_BYTES) {
        return Err(AppError::coded(
            "CODEX_DESKTOP_PROMPT_TOO_LARGE",
            format!("Codex desktop drafts are limited to {MAX_DESKTOP_PROMPT_BYTES} UTF-8 bytes; use a short summary and file references"),
        ));
    }
    let path = Path::new(cwd);
    if !path.is_absolute() || !path.is_dir() {
        return Err(AppError::coded(
            "CODEX_INVALID_WORKSPACE",
            "Codex needs an existing absolute local directory",
        ));
    }
    let canonical = dunce::canonicalize(path).map_err(|_| {
        AppError::coded(
            "CODEX_INVALID_WORKSPACE",
            "The Codex workspace is unavailable",
        )
    })?;
    let path_text = canonical.to_str().ok_or_else(|| {
        AppError::coded(
            "CODEX_INVALID_WORKSPACE",
            "The workspace path is not valid UTF-8",
        )
    })?;
    let mut url = Url::parse("codex://new").expect("static Codex URL");
    url.query_pairs_mut().append_pair("path", path_text);
    if let Some(prompt) = prompt {
        url.query_pairs_mut().append_pair("prompt", prompt);
    }
    Ok(url.into())
}

fn existing_thread_url(id: &str, prompt: Option<&str>) -> AppResult<String> {
    if id.is_empty()
        || id.len() > 128
        || id == "new"
        || !id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
    {
        return Err(AppError::coded(
            "CODEX_INVALID_THREAD",
            "Invalid Codex thread identity",
        ));
    }
    if prompt.is_some() {
        return Err(AppError::coded(
            "CODEX_DESKTOP_APPEND_UNSUPPORTED",
            "Existing Codex thread links cannot append a prompt; open a new desktop draft instead",
        ));
    }
    Ok(format!("codex://threads/{id}"))
}

#[cfg(test)]
#[path = "codex_desktop_tests.rs"]
mod tests;
