//! `POST /api/acp/handoff`：给一个 Agent Chat 换 ACP 引擎并做上下文交接（任意引擎 → 任意其他引擎）。
//!
//! 与桌面 `switchChatEngine` 同语义、同一份确定性摘要（`cc_panes_core::services::chat_handoff`）：
//! 客户端上传它手里的渲染层条目（桌面转写同形），这里
//! 1. 经 orchestrator 查源对话（cwd / 引擎 / 当前模型）与引擎清单，确认目标引擎可用；
//! 2. `dryRun` 只回摘要与预览；
//! 3. 否则在同一 cwd 用目标引擎新建对话，并回 `context`（`<handoff_context>` 块）。
//!    桌面是把它挂到**用户下一条消息**前面发出，客户端照做；只有调用方带了 `prompt`
//!    时这里才立即发出「摘要 + prompt」。没有可交接的正文时 `context` 为 null，照样换引擎。
//!
//! 鉴权 / 远程只读同其他 `/api/*`：它是 POST，只读模式下 403 `READ_ONLY`（会新建会话）。
//! 源对话保持不动（客户端可以回去）。旧版 web 没有这条路由时落到 `/api/acp/{*rest}`
//! 的白名单 → 404，客户端据此提示「电脑端版本过旧」。

use axum::{
    body::Bytes,
    extract::{Extension, State},
    http::{header, HeaderMap, HeaderValue, Method, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use cc_panes_core::services::chat_handoff::{
    engine_label, engine_side_label, pick_target_engine, plan_handoff, HandoffPlan,
    HandoffSummaryOptions,
};
use serde::Deserialize;
use serde_json::{json, Value};

use super::acp::{forward, is_safe_segment, request_origin, ACP_BODY_LIMIT};
use crate::state::AppState;
use crate::web_auth::DeviceTokenAuth;

/// 上传条目数上限（客户端应只传最近的条目；摘要本身另有 12k 字符上限）。
const MAX_ITEMS: usize = 5_000;
const MAX_PROMPT_CHARS: usize = 20_000;
/// 新会话刚 ready 时偶尔还不接 prompt（409）：等一下再试一次。
const PROMPT_RETRY_DELAY: std::time::Duration = std::time::Duration::from_millis(1_500);

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HandoffBody {
    source_chat_id: String,
    #[serde(default)]
    items: Vec<Value>,
    #[serde(default)]
    target_engine_id: String,
    /// 可选：立即随摘要发出的消息。缺省 = 不发，客户端把 `context` 挂到用户下一条消息前。
    #[serde(default)]
    prompt: Option<String>,
    #[serde(default)]
    dry_run: bool,
}

fn error(status: StatusCode, code: &str, message: &str) -> Response {
    (status, Json(json!({"code": code, "message": message}))).into_response()
}

/// 调 orchestrator 并解析 JSON：2xx → Ok；其余（含 503 / 透传的业务错误）→ 可直接回给客户端的 Response。
#[allow(clippy::result_large_err)] // Err 是直接回给客户端的 axum Response，只走一次，不值得装箱
async fn upstream_json(
    state: &AppState,
    method: Method,
    path: &str,
    origin: &str,
    body: Option<&Value>,
) -> Result<Value, Response> {
    let mut headers = HeaderMap::new();
    let bytes = match body {
        Some(body) => {
            headers.insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/json"),
            );
            Bytes::from(body.to_string())
        }
        None => Bytes::new(),
    };
    let response = forward(state, method, path, None, origin, &headers, bytes).await;
    if !response.status().is_success() {
        return Err(response);
    }
    let bytes = axum::body::to_bytes(response.into_body(), ACP_BODY_LIMIT)
        .await
        .map_err(|_| {
            error(
                StatusCode::BAD_GATEWAY,
                "ACP_ERROR",
                "CC-Panes desktop app returned an unreadable response",
            )
        })?;
    serde_json::from_slice(&bytes).map_err(|_| {
        error(
            StatusCode::BAD_GATEWAY,
            "ACP_ERROR",
            "CC-Panes desktop app returned invalid JSON",
        )
    })
}

/// 错误响应的说明文字（发首条消息失败时带给客户端）。
async fn response_message(response: Response) -> String {
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 64 * 1024)
        .await
        .unwrap_or_default();
    serde_json::from_slice::<Value>(&bytes)
        .ok()
        .and_then(|body| {
            body.get("message")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .filter(|message| !message.is_empty())
        .unwrap_or_else(|| format!("HTTP {}", status.as_u16()))
}

struct Source {
    engine_id: String,
    cwd: String,
    snapshot: Option<Value>,
}

#[allow(clippy::result_large_err)]
async fn load_source(state: &AppState, chat_id: &str, origin: &str) -> Result<Source, Response> {
    let chats = upstream_json(state, Method::GET, "/acp/chats", origin, None).await?;
    let row = chats
        .as_array()
        .and_then(|rows| {
            rows.iter()
                .find(|row| row.get("chatId").and_then(Value::as_str) == Some(chat_id))
        })
        .ok_or_else(|| {
            error(
                StatusCode::CONFLICT,
                "HANDOFF_SOURCE_NOT_FOUND",
                "The source chat is no longer running on the desktop",
            )
        })?;
    let field = |name: &str| {
        row.get(name)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    };
    let (engine_id, cwd) = (field("engineId"), field("cwd"));
    if cwd.is_empty() {
        return Err(error(
            StatusCode::CONFLICT,
            "HANDOFF_SOURCE_NOT_FOUND",
            "The source chat has no working directory",
        ));
    }
    // 快照只用来显示当前模型名：拿不到不阻断交接。
    let snapshot = upstream_json(
        state,
        Method::GET,
        &format!("/acp/chats/{chat_id}"),
        origin,
        None,
    )
    .await
    .ok()
    .and_then(|envelope| envelope.get("snapshot").cloned());
    Ok(Source {
        engine_id,
        cwd,
        snapshot,
    })
}

struct Prepared {
    source: Source,
    target_id: String,
    target_label: String,
    from_label: String,
}

#[allow(clippy::result_large_err)]
async fn prepare(state: &AppState, body: &HandoffBody, origin: &str) -> Result<Prepared, Response> {
    let source = load_source(state, &body.source_chat_id, origin).await?;
    let requested = body.target_engine_id.trim();
    if requested == source.engine_id {
        return Err(error(
            StatusCode::BAD_REQUEST,
            "HANDOFF_SAME_ENGINE",
            "The chat is already running on the target engine",
        ));
    }
    let engines = upstream_json(state, Method::GET, "/acp/engines", origin, None).await?;
    let engines = engines.as_array().cloned().unwrap_or_default();
    let (target_id, target_label) = pick_target_engine(&engines, requested).ok_or_else(|| {
        error(
            StatusCode::CONFLICT,
            "HANDOFF_ENGINE_UNAVAILABLE",
            "The target engine is not available on the desktop",
        )
    })?;
    let from_label = engine_side_label(
        &engine_label(&engines, &source.engine_id),
        source.snapshot.as_ref(),
    );
    Ok(Prepared {
        source,
        target_id,
        target_label,
        from_label,
    })
}

fn plan(items: &[Value], from_label: &str, to_label: &str) -> Option<HandoffPlan> {
    plan_handoff(items, &HandoffSummaryOptions::new(from_label, to_label))
}

fn prompt_id() -> String {
    use rand::RngCore;
    let mut bytes = [0u8; 12];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    format!("handoff-{hex}")
}

/// 立即发出的首条消息：摘要块在前、调用方消息在后（与桌面 submitReservedPrompt 同序）。
pub fn first_prompt_body(context: Option<&str>, prompt: &str, prompt_id: &str) -> Value {
    let mut blocks: Vec<Value> = context
        .map(|context| json!({"type": "text", "text": context}))
        .into_iter()
        .collect();
    blocks.push(json!({"type": "text", "text": prompt}));
    json!({"blocks": blocks, "promptId": prompt_id})
}

/// 发首条消息；新会话还没就绪（409）时重试一次。失败只回说明，不回滚已建的对话。
async fn send_first_prompt(
    state: &AppState,
    chat_id: &str,
    body: &Value,
    origin: &str,
) -> Option<String> {
    let path = format!("/acp/chats/{chat_id}/prompt");
    for attempt in 0..2 {
        match upstream_json(state, Method::POST, &path, origin, Some(body)).await {
            Ok(_) => return None,
            Err(response) if attempt == 0 && response.status() == StatusCode::CONFLICT => {
                tokio::time::sleep(PROMPT_RETRY_DELAY).await;
            }
            Err(response) => return Some(response_message(response).await),
        }
    }
    Some("The new chat did not accept the handoff message".to_string())
}

#[allow(clippy::result_large_err)] // Err 是直接回给客户端的 axum Response，只走一次
fn validate(body: &HandoffBody) -> Result<(), Response> {
    if !is_safe_segment(&body.source_chat_id) {
        return Err(error(
            StatusCode::BAD_REQUEST,
            "HANDOFF_BAD_REQUEST",
            "sourceChatId is invalid",
        ));
    }
    if body.target_engine_id.trim().is_empty() {
        return Err(error(
            StatusCode::BAD_REQUEST,
            "HANDOFF_BAD_REQUEST",
            "targetEngineId is required",
        ));
    }
    if body.items.len() > MAX_ITEMS {
        return Err(error(
            StatusCode::BAD_REQUEST,
            "HANDOFF_BAD_REQUEST",
            "Too many transcript items; send only the recent part",
        ));
    }
    if body
        .prompt
        .as_deref()
        .is_some_and(|prompt| prompt.chars().count() > MAX_PROMPT_CHARS)
    {
        return Err(error(
            StatusCode::BAD_REQUEST,
            "HANDOFF_BAD_REQUEST",
            "prompt is too long",
        ));
    }
    Ok(())
}

/// `POST /api/acp/handoff`。
pub async fn handoff(
    State(state): State<AppState>,
    device: Option<Extension<DeviceTokenAuth>>,
    body: Result<Json<HandoffBody>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let Json(body) = match body {
        Ok(body) => body,
        Err(rejection) => {
            return error(
                rejection.status(),
                "HANDOFF_BAD_REQUEST",
                &rejection.body_text(),
            )
        }
    };
    if let Err(response) = validate(&body) {
        return response;
    }
    let origin = request_origin(&state, device.as_ref().map(|Extension(auth)| auth));
    let prepared = match prepare(&state, &body, &origin).await {
        Ok(prepared) => prepared,
        Err(response) => return response,
    };
    let Prepared {
        source,
        target_id,
        target_label,
        from_label,
    } = prepared;
    let draft = plan(&body.items, &from_label, &target_label);
    let mut result = json!({
        "dryRun": body.dry_run,
        "sourceChatId": body.source_chat_id,
        "targetEngineId": target_id,
        "cwd": source.cwd,
        "fromLabel": from_label,
        "toLabel": target_label,
        "preview": draft.as_ref().map(|plan| &plan.preview),
        "context": draft.as_ref().map(|plan| &plan.context),
    });
    if body.dry_run {
        return Json(result).into_response();
    }
    let create = json!({"engineId": target_id, "cwd": source.cwd});
    let chat = match upstream_json(&state, Method::POST, "/acp/chats", &origin, Some(&create)).await
    {
        Ok(chat) => chat,
        Err(response) => return response,
    };
    let Some(chat_id) = chat
        .pointer("/snapshot/chatId")
        .and_then(Value::as_str)
        .map(str::to_string)
    else {
        return error(
            StatusCode::BAD_GATEWAY,
            "ACP_ERROR",
            "CC-Panes desktop app did not return the new chat id",
        );
    };
    // 新会话已知当前模型：目标侧标签同桌面「引擎 · 模型」。
    let to_label = engine_side_label(&target_label, chat.get("snapshot"));
    let plan = plan(&body.items, &from_label, &to_label);
    result["toLabel"] = json!(to_label);
    result["preview"] = json!(plan.as_ref().map(|plan| &plan.preview));
    result["context"] = json!(plan.as_ref().map(|plan| &plan.context));
    result["chat"] = chat;
    result["promptSent"] = json!(false);
    let instruction = body.prompt.as_deref().map(str::trim).unwrap_or_default();
    if !instruction.is_empty() {
        let id = prompt_id();
        let context = plan.as_ref().map(|plan| plan.context.as_str());
        let prompt = first_prompt_body(context, instruction, &id);
        let prompt_error = send_first_prompt(&state, &chat_id, &prompt, &origin).await;
        result["promptId"] = json!(id);
        result["promptSent"] = json!(prompt_error.is_none());
        result["promptError"] = json!(prompt_error);
    }
    Json(result).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_prompt_puts_context_before_instruction() {
        let body = first_prompt_body(Some("<handoff_context>x</handoff_context>"), "继续", "p1");
        assert_eq!(
            body["blocks"][0]["text"],
            "<handoff_context>x</handoff_context>"
        );
        assert_eq!(body["blocks"][1]["text"], "继续");
        assert_eq!(body["promptId"], "p1");
        let bare = first_prompt_body(None, "hi", "p2");
        assert_eq!(bare["blocks"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn prompt_ids_are_unique_and_prefixed() {
        let (a, b) = (prompt_id(), prompt_id());
        assert!(a.starts_with("handoff-") && a.len() == "handoff-".len() + 24);
        assert_ne!(a, b);
        assert!(is_safe_segment(&a));
    }
}
