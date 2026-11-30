//! 换引擎「上下文交接」的确定性摘要（任意 ACP 引擎 → 任意其他引擎）。
//!
//! 与桌面 `web/components/agentchat/chatHandoffSummary.ts` 同一套规则，不调用 LLM：
//! - 从渲染层条目（桌面转写同形：`{type:"user"|"assistant", text, parentToolCallId?}`、
//!   `{type:"tool_call", call:{status, kind, content, locations}}`）里摘 user / 主 agent
//!   assistant 正文，相邻同角色合并；
//! - 收集本对话改动过的文件（成功的 diff 块 + 已完成的编辑类工具位置），按首次出现去重；
//! - 倒序保留最近轮次、单条截断、总长封顶；放不下时保留最早一条用户提问作锚点。
//!
//! 结果是 `<handoff_context>…</handoff_context>` 文本块，作为新引擎会话里用户下一条消息的
//! 前置 text block 发出。cc-panes-web 的 `POST /api/acp/handoff` 用它给 iOS 端换引擎。
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashSet;

pub const HANDOFF_MAX_CHARS: usize = 12_000;
pub const HANDOFF_MAX_MESSAGE_CHARS: usize = 2_000;
pub const HANDOFF_MAX_FILES: usize = 50;
/// 交接上下文块的固定开头；后端据此不拿它当会话标题，客户端据此不当用户气泡渲染。
pub const HANDOFF_CONTEXT_PREFIX: &str = "<handoff_context>";
/// 预览里展示的首末消息摘录长度。
const PREVIEW_EXCERPT_CHARS: usize = 160;
const EDIT_KINDS: [&str; 3] = ["edit", "delete", "move"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HandoffRole {
    User,
    Assistant,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HandoffMessage {
    pub role: HandoffRole,
    pub text: String,
}

#[derive(Debug, Clone)]
pub struct HandoffSummaryOptions<'a> {
    pub from_label: &'a str,
    pub to_label: &'a str,
    /// 整段上限（含说明与文件列表），按字符计。
    pub max_chars: usize,
    /// 单条消息截断长度，按字符计。
    pub max_message_chars: usize,
}

impl<'a> HandoffSummaryOptions<'a> {
    pub fn new(from_label: &'a str, to_label: &'a str) -> Self {
        Self {
            from_label,
            to_label,
            max_chars: HANDOFF_MAX_CHARS,
            max_message_chars: HANDOFF_MAX_MESSAGE_CHARS,
        }
    }
}

/// 确认框里展示「会带过去什么」。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HandoffPreview {
    pub from_label: String,
    pub to_label: String,
    pub user_messages: usize,
    pub assistant_messages: usize,
    /// 因总长封顶被省略的消息条数（0 = 全部带上，单条仍可能被截断）。
    pub omitted_messages: usize,
    pub file_count: usize,
    pub files: Vec<String>,
    pub context_chars: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first_user_message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_assistant_message: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HandoffPlan {
    pub context: String,
    pub preview: HandoffPreview,
}

fn char_len(text: &str) -> usize {
    text.chars().count()
}

fn truncate(text: &str, limit: usize) -> String {
    if char_len(text) <= limit {
        return text.to_string();
    }
    let head: String = text.chars().take(limit.saturating_sub(16)).collect();
    format!("{} …[truncated]", head.trim_end())
}

fn excerpt(text: &str) -> String {
    let single_line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if char_len(&single_line) <= PREVIEW_EXCERPT_CHARS {
        return single_line;
    }
    let head: String = single_line.chars().take(PREVIEW_EXCERPT_CHARS).collect();
    format!("{}…", head.trim_end())
}

pub fn is_handoff_context(text: &str) -> bool {
    text.trim_start().starts_with(HANDOFF_CONTEXT_PREFIX)
}

/// user / 主 agent 的 assistant 正文；相邻同角色合并（工具卡把一条回复切成多段）。
/// 之前交接带来的上下文块不再二次携带（其内容已在更早的消息里）。
pub fn collect_handoff_messages(items: &[Value]) -> Vec<HandoffMessage> {
    let mut messages: Vec<HandoffMessage> = Vec::new();
    for item in items {
        let role = match item.get("type").and_then(Value::as_str) {
            Some("user") => HandoffRole::User,
            Some("assistant") => HandoffRole::Assistant,
            _ => continue,
        };
        let is_sub_agent = item
            .get("parentToolCallId")
            .and_then(Value::as_str)
            .is_some_and(|id| !id.is_empty());
        if role == HandoffRole::Assistant && is_sub_agent {
            continue;
        }
        let text = item
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        if text.is_empty() || is_handoff_context(text) {
            continue;
        }
        match messages.last_mut() {
            Some(last) if last.role == role => {
                last.text.push_str("\n\n");
                last.text.push_str(text);
            }
            _ => messages.push(HandoffMessage {
                role,
                text: text.to_string(),
            }),
        }
    }
    messages
}

/// 成功的 diff 块：status=completed、有 path、newText 是字符串、oldText 是字符串或 null 且与新内容不同。
fn completed_diff_paths(call: &Value) -> Vec<&str> {
    let Some(content) = call.get("content").and_then(Value::as_array) else {
        return Vec::new();
    };
    content
        .iter()
        .filter(|block| block.get("type").and_then(Value::as_str) == Some("diff"))
        .filter(|block| {
            let new_text = block.get("newText").and_then(Value::as_str);
            let old_text = block.get("oldText");
            let old_ok = matches!(old_text, Some(Value::String(_)) | Some(Value::Null) | None);
            new_text.is_some() && old_ok && old_text.and_then(Value::as_str) != new_text
        })
        .filter_map(|block| block.get("path").and_then(Value::as_str))
        .collect()
}

/// 本对话里改动过的文件（成功的 diff 块 + 已完成的编辑类工具位置），按首次出现排序去重。
pub fn collect_edited_files(items: &[Value]) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut files = Vec::new();
    let mut add = |path: &str| {
        let trimmed = path.trim();
        if !trimmed.is_empty() && seen.insert(trimmed.to_string()) {
            files.push(trimmed.to_string());
        }
    };
    for item in items {
        if item.get("type").and_then(Value::as_str) != Some("tool_call") {
            continue;
        }
        let Some(call) = item.get("call") else {
            continue;
        };
        if call.get("status").and_then(Value::as_str) != Some("completed") {
            continue;
        }
        for path in completed_diff_paths(call) {
            add(path);
        }
        let is_edit = call
            .get("kind")
            .and_then(Value::as_str)
            .is_some_and(|kind| EDIT_KINDS.contains(&kind));
        if !is_edit {
            continue;
        }
        for location in call
            .get("locations")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            if let Some(path) = location.get("path").and_then(Value::as_str) {
                add(path);
            }
        }
    }
    files
}

fn format_message(message: &HandoffMessage, limit: usize) -> String {
    let label = match message.role {
        HandoffRole::User => "User",
        HandoffRole::Assistant => "Assistant",
    };
    format!("[{label}]\n{}", truncate(&message.text, limit))
}

struct Body {
    parts: Vec<String>,
    omitted: usize,
}

/// 放不下全部时：保留最早一条用户提问（任务起点）+ 尽量多的最近轮次，中间注明省略。
fn fit_messages(messages: &[HandoffMessage], max_message_chars: usize, budget: usize) -> Body {
    let rendered: Vec<String> = messages
        .iter()
        .map(|message| format_message(message, max_message_chars))
        .collect();
    let joined: usize = rendered.iter().map(|part| char_len(part) + 2).sum();
    if joined <= budget {
        return Body {
            parts: rendered,
            omitted: 0,
        };
    }
    let first_user = messages
        .iter()
        .position(|message| message.role == HandoffRole::User);
    let anchor =
        first_user.map(|index| format_message(&messages[index], max_message_chars.min(budget / 4)));
    let omission_reserve = 64;
    let anchor_cost = anchor.as_ref().map_or(0, |anchor| char_len(anchor) + 2);
    let mut remaining = budget.saturating_sub(anchor_cost + omission_reserve);
    let start = first_user.map_or(0, |index| index + 1);
    let mut recent: Vec<String> = Vec::new();
    for part in rendered[start..].iter().rev() {
        let cost = char_len(part) + 2;
        if cost > remaining {
            break;
        }
        recent.insert(0, part.clone());
        remaining -= cost;
    }
    let omitted = rendered.len() - recent.len() - usize::from(anchor.is_some());
    let mut parts = Vec::with_capacity(recent.len() + 2);
    parts.extend(anchor);
    if omitted > 0 {
        parts.push(format!("[… {omitted} earlier message(s) omitted …]"));
    }
    parts.extend(recent);
    Body { parts, omitted }
}

fn render_summary(
    messages: &[HandoffMessage],
    files: &[String],
    options: &HandoffSummaryOptions<'_>,
) -> Option<(String, usize)> {
    if messages.is_empty() && files.is_empty() {
        return None;
    }
    let header = [
        HANDOFF_CONTEXT_PREFIX.to_string(),
        format!(
            "This conversation was previously handled by {} and has been handed off to you ({}).",
            options.from_label, options.to_label
        ),
        "Below is a deterministic excerpt of the earlier conversation for context only. Do not reply to it directly;".to_string(),
        "answer the user's new message that follows this block.".to_string(),
    ]
    .join("\n");
    let shown = &files[..files.len().min(HANDOFF_MAX_FILES)];
    let file_section = if files.is_empty() {
        String::new()
    } else {
        let mut lines = vec![
            String::new(),
            "## Files changed in this conversation".to_string(),
        ];
        lines.extend(shown.iter().map(|path| format!("- {path}")));
        if files.len() > shown.len() {
            lines.push(format!("- … {} more", files.len() - shown.len()));
        }
        lines.join("\n")
    };
    let footer = "</handoff_context>";
    let section_title = "\n## Earlier conversation (oldest first)\n";
    let fixed = char_len(&header)
        + char_len(&file_section)
        + char_len(footer)
        + char_len(section_title)
        + 2;
    let budget = options.max_chars.saturating_sub(fixed);
    let body = fit_messages(messages, options.max_message_chars, budget);
    let transcript = if body.parts.is_empty() {
        String::new()
    } else {
        format!("{section_title}{}", body.parts.join("\n\n"))
    };
    Some((
        format!("{header}\n{transcript}{file_section}\n{footer}"),
        body.omitted,
    ))
}

/// 生成交接上下文；没有任何正文和文件改动时返回 None（无需交接）。
pub fn build_handoff_summary(
    messages: &[HandoffMessage],
    files: &[String],
    options: &HandoffSummaryOptions<'_>,
) -> Option<String> {
    render_summary(messages, files, options).map(|(summary, _)| summary)
}

/// 从条目一步得到上下文块 + 预览。None = 没有可携带的内容。
pub fn plan_handoff(items: &[Value], options: &HandoffSummaryOptions<'_>) -> Option<HandoffPlan> {
    let messages = collect_handoff_messages(items);
    let files = collect_edited_files(items);
    let (context, omitted) = render_summary(&messages, &files, options)?;
    let count = |role| messages.iter().filter(|m| m.role == role).count();
    let preview = HandoffPreview {
        from_label: options.from_label.to_string(),
        to_label: options.to_label.to_string(),
        user_messages: count(HandoffRole::User),
        assistant_messages: count(HandoffRole::Assistant),
        omitted_messages: omitted,
        file_count: files.len(),
        files: files.iter().take(HANDOFF_MAX_FILES).cloned().collect(),
        context_chars: char_len(&context),
        first_user_message: messages
            .iter()
            .find(|m| m.role == HandoffRole::User)
            .map(|m| excerpt(&m.text)),
        last_assistant_message: messages
            .iter()
            .rev()
            .find(|m| m.role == HandoffRole::Assistant)
            .map(|m| excerpt(&m.text)),
    };
    Some(HandoffPlan { context, preview })
}

/// 当前模型的展示名：configOptions 的 model 类别优先，其次 legacy `models`。
pub fn snapshot_model_label(snapshot: &Value) -> Option<String> {
    let config = snapshot
        .get("configOptions")
        .and_then(Value::as_array)
        .and_then(|options| {
            options
                .iter()
                .find(|option| option.get("category").and_then(Value::as_str) == Some("model"))
        });
    if let Some(current) = config
        .and_then(|config| config.get("currentValue"))
        .filter(|value| !value.is_null())
    {
        let current_text = match current {
            Value::String(text) => text.clone(),
            other => other.to_string(),
        };
        let named = config
            .and_then(|config| config.get("options"))
            .and_then(Value::as_array)
            .and_then(|choices| {
                choices
                    .iter()
                    .find(|choice| choice.get("value") == Some(current))
            })
            .and_then(|choice| choice.get("name"))
            .and_then(Value::as_str)
            .filter(|name| !name.is_empty());
        return named
            .map(str::to_string)
            .or_else(|| (!current_text.is_empty()).then_some(current_text));
    }
    let models = snapshot.get("models")?;
    let model_id = models
        .get("currentModelId")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())?;
    let named = models
        .get("availableModels")
        .and_then(Value::as_array)
        .and_then(|list| {
            list.iter()
                .find(|model| model.get("modelId").and_then(Value::as_str) == Some(model_id))
        })
        .and_then(|model| model.get("name"))
        .and_then(Value::as_str)
        .filter(|name| !name.is_empty());
    Some(named.unwrap_or(model_id).to_string())
}

/// 「引擎 · 模型」；模型未知或与引擎名相同时只有引擎名。
pub fn engine_side_label(engine_label: &str, snapshot: Option<&Value>) -> String {
    match snapshot.and_then(snapshot_model_label) {
        Some(model) if model != engine_label => format!("{engine_label} · {model}"),
        _ => engine_label.to_string(),
    }
}

/// 引擎清单（`GET /acp/engines` 的数组）里找目标引擎：必须存在且可用（同桌面
/// `handoffTargets`，不偏好任何引擎）。返回 (id, label)。
pub fn pick_target_engine(engines: &[Value], requested: &str) -> Option<(String, String)> {
    let requested = requested.trim();
    let engine = engines.iter().find(|engine| {
        engine.get("id").and_then(Value::as_str) == Some(requested)
            && engine.get("available").and_then(Value::as_bool) == Some(true)
    })?;
    let id = engine.get("id").and_then(Value::as_str)?.to_string();
    Some((id.clone(), engine_label(engines, &id)))
}

/// 引擎展示名：清单里有就用清单的 label，否则用 id。
pub fn engine_label(engines: &[Value], engine_id: &str) -> String {
    engines
        .iter()
        .find(|engine| engine.get("id").and_then(Value::as_str) == Some(engine_id))
        .and_then(|engine| engine.get("label").and_then(Value::as_str))
        .filter(|label| !label.is_empty())
        .unwrap_or(engine_id)
        .to_string()
}

#[cfg(test)]
#[path = "chat_handoff_tests.rs"]
mod tests;
