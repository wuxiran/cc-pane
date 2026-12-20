//! 派发归属：谁派的这个任务，写进派发信封（`origin` / `parentSessionId` /
//! `parentTabId` / `parentChatId` / `parentTitle` / `restoredFromBindingId`）。
//!
//! 调用方身份只来自 MCP 地址上的查询参数：
//! - 终端里的 CLI：`launchId=`（cli-adapters 写 MCP 配置时附带）→ 当前 PTY 会话 → 标签；
//! - Agent 对话 / Bot / Automation：`acpChatId=`（对话没有 PTY；桌面对话的 chat id 就是标签 id）。
//!
//! 两者都没有（cc-panes-ctl 在 CC-Panes 外运行、REST、外部 MCP 客户端）时记 `external`。
//! 恢复（resume）旧任务而调用方未知时，沿用旧任务的父信息（`restore`）。
use super::*;
use crate::dispatch_attribution::AUTOMATION_CHAT_PREFIX;
use crate::dispatch_attribution::BOT_CHAT_PREFIX;
use cc_panes_core::models::{TaskDispatchEnvelope, TaskDispatchMode, TaskDispatchOrigin};

// `InheritedAttribution` 在 `crate::dispatch_attribution`（docs/123 S6）。
pub use crate::dispatch_attribution::InheritedAttribution;

/// 本次 MCP 调用的调用方。
#[derive(Debug, Clone, Default)]
pub struct DispatchCaller {
    pub launch_id: Option<String>,
    /// 调用方终端当前的 PTY 会话（由 launchId 反查）。
    pub session_id: Option<String>,
    pub chat_id: Option<String>,
}

impl DispatchCaller {
    fn is_known(&self) -> bool {
        self.launch_id.is_some() || self.session_id.is_some() || self.chat_id.is_some()
    }
}

/// MCP 地址上的 `acpChatId=`（URL 编码）→ 调用方对话 id。
pub fn caller_chat_id_from_extensions(extensions: &Extensions) -> Option<String> {
    // 访客调用方的身份只有授权里的 launchId，URL 上的对话 id 不认。
    if caller_guest_from_extensions(extensions).is_some() {
        return None;
    }
    extensions
        .get::<http::request::Parts>()
        .and_then(|parts| parts.uri.query())
        .and_then(|query| {
            query.split('&').find_map(|pair| {
                let value = pair.strip_prefix("acpChatId=")?;
                let value = urlencoding::decode(value).ok()?.trim().to_string();
                (!value.is_empty()).then_some(value)
            })
        })
}

/// 对话 id 的来源种类：`bot-…` = Bot，`auto-…` = Automation，其余是桌面 Agent 对话。
pub fn chat_origin(chat_id: &str) -> TaskDispatchOrigin {
    if chat_id.starts_with(BOT_CHAT_PREFIX) {
        TaskDispatchOrigin::Bot
    } else if chat_id.starts_with(AUTOMATION_CHAT_PREFIX) {
        TaskDispatchOrigin::Automation
    } else {
        TaskDispatchOrigin::AgentChat
    }
}

fn non_empty(value: Option<String>) -> Option<String> {
    value
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

/// 按调用方填父信息与来源（不含标签 / 标题：那要问前端，见 `attribute_dispatch`）。
///
/// - 显式 parentBindingId / parentSessionId 优先，不被调用方覆盖；
/// - 终端调用方：parentSessionId = 调用方 PTY；
/// - 对话调用方：parentChatId = 对话 id；
/// - `internal_origin`（workflow / retry 等内部派发）优先于推断的来源。
pub fn apply_caller(
    envelope: &mut TaskDispatchEnvelope,
    caller: &DispatchCaller,
    internal_origin: Option<TaskDispatchOrigin>,
) {
    let explicit_parent =
        envelope.parent_binding_id.is_some() || envelope.parent_session_id.is_some();
    if let Some(chat_id) = caller.chat_id.as_deref() {
        envelope.parent_chat_id = Some(chat_id.to_string());
    } else if !explicit_parent {
        envelope.parent_session_id = caller.session_id.clone();
    }
    envelope.origin = Some(internal_origin.unwrap_or_else(|| {
        if let Some(chat_id) = caller.chat_id.as_deref() {
            chat_origin(chat_id)
        } else if caller.is_known() {
            TaskDispatchOrigin::Terminal
        } else {
            TaskDispatchOrigin::External
        }
    }));
}

/// 恢复派发：记下延续的旧任务；调用方未知（且没显式父信息）时沿用旧任务的父信息。
/// 返回沿用的旧 parentTabId（实时找不到派发方标签时用）。
pub fn apply_restore(
    envelope: &mut TaskDispatchEnvelope,
    caller_known: bool,
    previous_id: &str,
    previous: Option<&TaskDispatchEnvelope>,
) -> Option<String> {
    envelope.restored_from_binding_id = Some(previous_id.to_string());
    let explicit_parent =
        envelope.parent_binding_id.is_some() || envelope.parent_session_id.is_some();
    if caller_known || explicit_parent {
        return None;
    }
    let previous = previous.filter(|previous| previous.has_parent())?;
    envelope.parent_session_id = previous.parent_session_id.clone();
    envelope.parent_chat_id = previous.parent_chat_id.clone();
    envelope.parent_title = previous.parent_title.clone();
    if envelope.origin == Some(TaskDispatchOrigin::External) {
        envelope.origin = Some(TaskDispatchOrigin::Restore);
    }
    previous.parent_tab_id.clone()
}

/// 同一 CLI 对话（resumeId）以前派过的任务里最近的一条（优先有父信息的）。
/// `bindings` 已按旧 → 新给出也无妨：这里按 updatedAt 取最新。
pub fn pick_restored_binding(bindings: Vec<TaskBinding>) -> Option<TaskBinding> {
    let has_parent = |binding: &TaskBinding| {
        dispatch_envelope_from_binding(binding).is_ok_and(|envelope| envelope.has_parent())
    };
    let newest = |list: Vec<TaskBinding>| {
        list.into_iter()
            .max_by(|a, b| a.updated_at.cmp(&b.updated_at))
    };
    let (with_parent, without): (Vec<_>, Vec<_>) = bindings.into_iter().partition(has_parent);
    newest(with_parent).or_else(|| newest(without))
}

impl McpToolHandler {
    /// 调用方身份（launchId → PTY 会话；acpChatId → 对话）。
    pub fn dispatch_caller(&self, extensions: &Extensions) -> DispatchCaller {
        let chat_id = caller_chat_id_from_extensions(extensions);
        let launch_id = caller_launch_id_from_extensions(extensions);
        let session_id = if chat_id.is_some() {
            None
        } else {
            self.resolve_parent_session_from_caller(launch_id.clone())
        };
        DispatchCaller {
            launch_id,
            session_id,
            chat_id,
        }
    }

    /// 同一 resumeId 以前的任务：resumeId → 启动记录里的 PTY 会话 → 那些会话的 TaskBinding。
    fn find_restored_binding(&self, resume_id: &str) -> Option<TaskBinding> {
        let records = self
            .state
            .launch_history_service
            .list_by_resume_session_id(resume_id, 20)
            .map_err(|error| warn!(%error, "dispatch: launch history lookup for restore failed"))
            .ok()?;
        let mut seen = HashSet::new();
        let bindings = records
            .into_iter()
            .filter_map(|record| record.pty_session_id)
            .filter(|session| seen.insert(session.clone()))
            .filter_map(|session| {
                self.state
                    .task_binding_service
                    .find_by_session_id(&session)
                    .ok()
                    .flatten()
            })
            .collect();
        pick_restored_binding(bindings)
    }

    /// 对话 / Bot 的显示名。
    async fn chat_title(&self, chat_id: &str) -> Option<String> {
        match chat_origin(chat_id) {
            TaskDispatchOrigin::Bot => {
                let bots = self.state.late_services.bot_names.get()?;
                let bot_id = chat_id.strip_prefix(BOT_CHAT_PREFIX)?;
                non_empty(bots.bot_name(bot_id))
            }
            TaskDispatchOrigin::AgentChat => {
                let chats = self.state.late_services.acp_chat.get()?;
                chats.chat_title(chat_id).await
            }
            _ => None,
        }
    }

    /// 给派发信封填归属。`inherited_tab_id` / `inherited` 来自重派（重试）的旧信封。
    pub async fn attribute_dispatch(
        &self,
        envelope: &mut TaskDispatchEnvelope,
        extensions: &Extensions,
        internal_origin: Option<TaskDispatchOrigin>,
        inherited_tab_id: Option<String>,
        inherited: Option<InheritedAttribution>,
    ) {
        let caller = self.dispatch_caller(extensions);
        apply_caller(envelope, &caller, internal_origin);

        let mut inherited_tab_id = inherited_tab_id;
        if let Some(inherited) = inherited {
            if envelope.parent_chat_id.is_none() {
                envelope.parent_chat_id = inherited.parent_chat_id;
            }
            if envelope.parent_title.is_none() {
                envelope.parent_title = inherited.parent_title;
            }
            if envelope.parent_binding_id.is_none()
                && envelope.parent_session_id.is_none()
                && envelope.parent_chat_id.is_none()
            {
                envelope.parent_session_id = inherited.parent_session_id;
            }
        }
        if envelope.mode == TaskDispatchMode::Resume && internal_origin.is_none() {
            if let Some(resume_id) = envelope.resume_id.clone() {
                if let Some(previous) = self.find_restored_binding(&resume_id) {
                    let previous_envelope = dispatch_envelope_from_binding(&previous).ok();
                    let previous_tab = apply_restore(
                        envelope,
                        caller.is_known(),
                        &previous.id,
                        previous_envelope.as_ref(),
                    );
                    inherited_tab_id = inherited_tab_id.or(previous_tab);
                }
            }
        }

        // 对话调用方用对话 id 找标签；终端用显式父会话优先，其次调用方自己。
        let session_for_tab = envelope
            .parent_session_id
            .clone()
            .or_else(|| caller.session_id.clone());
        let live = tab_messaging::resolve_dispatcher_tab(
            &self.state,
            caller.launch_id.as_deref(),
            session_for_tab.as_deref(),
            caller.chat_id.as_deref(),
        )
        .await;
        // 桌面 Agent 对话的 chat id 就是它的标签 id：前端没回包也照记。
        let chat_tab = caller
            .chat_id
            .as_deref()
            .filter(|chat_id| chat_origin(chat_id) == TaskDispatchOrigin::AgentChat)
            .map(str::to_string);
        let live_title = live.as_ref().and_then(|tab| tab.title.clone());
        envelope.parent_tab_id = choose_parent_tab_id(
            live.map(|tab| tab.tab_id).or(chat_tab),
            inherited_tab_id,
            envelope.parent_tab_id.take(),
        );

        let chat_title = match caller.chat_id.as_deref() {
            Some(chat_id) => self.chat_title(chat_id).await,
            None => None,
        };
        if let Some(title) = non_empty(chat_title).or(non_empty(live_title)) {
            envelope.parent_title = Some(title);
        }
    }
}

#[cfg(test)]
#[path = "dispatch_attribution_tests.rs"]
mod tests;
