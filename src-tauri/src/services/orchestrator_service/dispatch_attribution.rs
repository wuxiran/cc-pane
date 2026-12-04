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
use crate::services::automation_service::AUTOMATION_CHAT_PREFIX;
use crate::services::bot_service::BOT_CHAT_PREFIX;
use crate::services::{AcpChatService, BotService};
use cc_panes_core::models::{TaskDispatchEnvelope, TaskDispatchMode, TaskDispatchOrigin};

/// 重派（重试）时从旧信封带过来的归属；这类派发没有调用方身份。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct InheritedAttribution {
    pub(super) parent_chat_id: Option<String>,
    pub(super) parent_title: Option<String>,
}

impl InheritedAttribution {
    pub(super) fn from_envelope(envelope: &TaskDispatchEnvelope) -> Option<Self> {
        let inherited = Self {
            parent_chat_id: envelope.parent_chat_id.clone(),
            parent_title: envelope.parent_title.clone(),
        };
        (inherited != Self::default()).then_some(inherited)
    }
}

/// 本次 MCP 调用的调用方。
#[derive(Debug, Clone, Default)]
pub(super) struct DispatchCaller {
    pub(super) launch_id: Option<String>,
    /// 调用方终端当前的 PTY 会话（由 launchId 反查）。
    pub(super) session_id: Option<String>,
    pub(super) chat_id: Option<String>,
}

impl DispatchCaller {
    fn is_known(&self) -> bool {
        self.launch_id.is_some() || self.session_id.is_some() || self.chat_id.is_some()
    }
}

/// MCP 地址上的 `acpChatId=`（URL 编码）→ 调用方对话 id。
pub(super) fn caller_chat_id_from_extensions(extensions: &Extensions) -> Option<String> {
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
pub(super) fn chat_origin(chat_id: &str) -> TaskDispatchOrigin {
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
pub(super) fn apply_caller(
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
pub(super) fn apply_restore(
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
pub(super) fn pick_restored_binding(bindings: Vec<TaskBinding>) -> Option<TaskBinding> {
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
    pub(super) fn dispatch_caller(&self, extensions: &Extensions) -> DispatchCaller {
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
                let bots = self.state.app_handle.try_state::<Arc<BotService>>()?;
                let bot_id = chat_id.strip_prefix(BOT_CHAT_PREFIX)?;
                non_empty(bots.get(bot_id).ok().map(|bot| bot.name))
            }
            TaskDispatchOrigin::AgentChat => {
                let chats = self
                    .state
                    .app_handle
                    .try_state::<Arc<AcpChatService>>()?
                    .inner()
                    .clone();
                chats.chat_title(chat_id).await
            }
            _ => None,
        }
    }

    /// 给派发信封填归属。`inherited_tab_id` / `inherited` 来自重派（重试）的旧信封。
    pub(super) async fn attribute_dispatch(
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
mod tests {
    use super::*;
    use cc_panes_core::models::TaskDispatchRequest;
    use cc_panes_core::services::TaskDispatchService;

    fn envelope() -> TaskDispatchEnvelope {
        TaskDispatchService::default()
            .plan(TaskDispatchRequest {
                cli_tool: Some("claude".into()),
                project_path: "/repo".into(),
                prompt: Some("do it".into()),
                ..Default::default()
            })
            .unwrap()
            .envelope
    }

    fn resume_envelope() -> TaskDispatchEnvelope {
        let mut envelope = envelope();
        envelope.mode = TaskDispatchMode::Resume;
        envelope.resume_id = Some("conv-1".into());
        envelope
    }

    fn extensions_for(uri: &str) -> Extensions {
        let (parts, ()) = http::Request::builder()
            .uri(uri)
            .body(())
            .unwrap()
            .into_parts();
        let mut extensions = Extensions::new();
        extensions.insert(parts);
        extensions
    }

    #[test]
    fn chat_caller_is_read_from_the_mcp_url() {
        let ext = extensions_for("/mcp?token=t&acpChatId=tab%2Dchat%201");
        assert_eq!(
            caller_chat_id_from_extensions(&ext).as_deref(),
            Some("tab-chat 1")
        );
        let ext = extensions_for("/mcp?token=t&launchId=launch-1");
        assert!(caller_chat_id_from_extensions(&ext).is_none());
        assert_eq!(
            caller_launch_id_from_extensions(&ext).as_deref(),
            Some("launch-1")
        );
        assert!(caller_chat_id_from_extensions(&extensions_for("/mcp?acpChatId=")).is_none());
    }

    #[test]
    fn terminal_caller_becomes_the_parent_session() {
        let mut env = envelope();
        let caller = DispatchCaller {
            launch_id: Some("launch-master".into()),
            session_id: Some("pty-master".into()),
            chat_id: None,
        };
        apply_caller(&mut env, &caller, None);
        assert_eq!(env.parent_session_id.as_deref(), Some("pty-master"));
        assert_eq!(env.origin, Some(TaskDispatchOrigin::Terminal));
        assert!(env.parent_chat_id.is_none());
    }

    #[test]
    fn terminal_caller_with_unresolved_session_is_still_terminal() {
        let mut env = envelope();
        let caller = DispatchCaller {
            launch_id: Some("launch-master".into()),
            ..Default::default()
        };
        apply_caller(&mut env, &caller, None);
        assert!(env.parent_session_id.is_none());
        assert_eq!(env.origin, Some(TaskDispatchOrigin::Terminal));
    }

    #[test]
    fn explicit_parent_session_is_not_overridden_by_the_caller() {
        let mut env = envelope();
        env.parent_session_id = Some("pty-explicit".into());
        let caller = DispatchCaller {
            launch_id: Some("launch-relay".into()),
            session_id: Some("pty-relay".into()),
            chat_id: None,
        };
        apply_caller(&mut env, &caller, None);
        assert_eq!(env.parent_session_id.as_deref(), Some("pty-explicit"));
    }

    #[test]
    fn agent_chat_bot_and_automation_callers_record_the_chat() {
        for (chat, origin) in [
            ("tab-chat-1", TaskDispatchOrigin::AgentChat),
            ("bot-42", TaskDispatchOrigin::Bot),
            ("auto-nightly-1700000000000", TaskDispatchOrigin::Automation),
        ] {
            let mut env = envelope();
            let caller = DispatchCaller {
                chat_id: Some(chat.into()),
                ..Default::default()
            };
            apply_caller(&mut env, &caller, None);
            assert_eq!(env.parent_chat_id.as_deref(), Some(chat));
            assert_eq!(env.origin, Some(origin));
            assert!(env.parent_session_id.is_none());
        }
    }

    #[test]
    fn anonymous_callers_are_external_and_internal_origin_wins() {
        let mut env = envelope();
        apply_caller(&mut env, &DispatchCaller::default(), None);
        assert_eq!(env.origin, Some(TaskDispatchOrigin::External));
        assert!(!env.has_parent());

        let mut env = envelope();
        env.parent_binding_id = Some("wf".into());
        apply_caller(
            &mut env,
            &DispatchCaller::default(),
            Some(TaskDispatchOrigin::Workflow),
        );
        assert_eq!(env.origin, Some(TaskDispatchOrigin::Workflow));
    }

    #[test]
    fn restore_without_caller_inherits_the_original_master() {
        let mut previous = envelope();
        previous.parent_session_id = Some("pty-old-master".into());
        previous.parent_tab_id = Some("tab-master".into());
        previous.parent_title = Some("WCS 主控".into());
        previous.origin = Some(TaskDispatchOrigin::Terminal);

        let mut env = resume_envelope();
        apply_caller(&mut env, &DispatchCaller::default(), None);
        let tab = apply_restore(&mut env, false, "binding-old", Some(&previous));
        assert_eq!(tab.as_deref(), Some("tab-master"));
        assert_eq!(env.restored_from_binding_id.as_deref(), Some("binding-old"));
        assert_eq!(env.parent_session_id.as_deref(), Some("pty-old-master"));
        assert_eq!(env.parent_title.as_deref(), Some("WCS 主控"));
        assert_eq!(env.origin, Some(TaskDispatchOrigin::Restore));
    }

    #[test]
    fn restore_inherits_an_agent_chat_master() {
        let mut previous = envelope();
        previous.parent_chat_id = Some("tab-chat".into());
        previous.parent_tab_id = Some("tab-chat".into());
        let mut env = resume_envelope();
        apply_caller(&mut env, &DispatchCaller::default(), None);
        apply_restore(&mut env, false, "binding-old", Some(&previous));
        assert_eq!(env.parent_chat_id.as_deref(), Some("tab-chat"));
    }

    #[test]
    fn restore_by_a_live_master_keeps_the_live_master() {
        let mut previous = envelope();
        previous.parent_session_id = Some("pty-old-master".into());
        let mut env = resume_envelope();
        let caller = DispatchCaller {
            launch_id: Some("launch-new".into()),
            session_id: Some("pty-new-master".into()),
            chat_id: None,
        };
        apply_caller(&mut env, &caller, None);
        let tab = apply_restore(&mut env, true, "binding-old", Some(&previous));
        assert!(tab.is_none());
        assert_eq!(env.parent_session_id.as_deref(), Some("pty-new-master"));
        assert_eq!(env.origin, Some(TaskDispatchOrigin::Terminal));
        assert_eq!(env.restored_from_binding_id.as_deref(), Some("binding-old"));
    }

    #[test]
    fn restore_of_a_parentless_task_stays_external() {
        let previous = envelope();
        let mut env = resume_envelope();
        apply_caller(&mut env, &DispatchCaller::default(), None);
        assert!(apply_restore(&mut env, false, "binding-old", Some(&previous)).is_none());
        assert_eq!(env.origin, Some(TaskDispatchOrigin::External));
        assert!(!env.has_parent());
    }

    fn binding(id: &str, updated_at: &str, parent: Option<&str>) -> TaskBinding {
        let mut env = envelope();
        env.binding_id = Some(id.into());
        env.parent_session_id = parent.map(str::to_string);
        serde_json::from_value(serde_json::json!({
            "id": id, "title": id, "role": "task", "projectPath": "/repo", "cliTool": "claude",
            "status": "running", "progress": 0, "sortOrder": 0,
            "createdAt": updated_at, "updatedAt": updated_at,
            "metadata": {"dispatchEnvelope": env}
        }))
        .unwrap()
    }

    #[test]
    fn picks_the_newest_earlier_task_preferring_one_with_a_parent() {
        let picked = pick_restored_binding(vec![
            binding(
                "old-with-parent",
                "2026-11-30T10:00:00Z",
                Some("pty-master"),
            ),
            binding("newer-without", "2026-12-01T10:00:00Z", None),
            binding(
                "mid-with-parent",
                "2026-11-30T12:00:00Z",
                Some("pty-master"),
            ),
        ])
        .unwrap();
        assert_eq!(picked.id, "mid-with-parent");
        let fallback =
            pick_restored_binding(vec![binding("only", "2026-12-01T10:00:00Z", None)]).unwrap();
        assert_eq!(fallback.id, "only");
        assert!(pick_restored_binding(Vec::new()).is_none());
    }

    #[test]
    fn retry_carries_the_chat_parent() {
        let mut env = envelope();
        env.parent_chat_id = Some("tab-chat".into());
        env.parent_title = Some("主控".into());
        let inherited = InheritedAttribution::from_envelope(&env).unwrap();
        assert_eq!(inherited.parent_chat_id.as_deref(), Some("tab-chat"));
        assert!(InheritedAttribution::from_envelope(&envelope()).is_none());
    }
}
