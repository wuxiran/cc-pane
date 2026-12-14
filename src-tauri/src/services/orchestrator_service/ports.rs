//! 编排端口的 Tauri 实现（docs/123 S6 第三片拆出）：[`TauriUi`]、[`TauriNotifier`]、
//! 惰性解析器的 Tauri 构造（[`FromTauri`]）、[`DesktopLateServices`] 与 src-tauri 服务对
//! `host_ports` 窄端口的实现。宿主无关的端口定义（trait、`events`、`FrontendQuery`、`Late`、
//! `LateServices`）在 `ports_shared.rs`，这里原样 re-export，`ports::X` 路径不变。
use super::*;
use crate::services::NotificationTriggerResult;
use cc_panes_orchestrator::host_ports;
pub(crate) use cc_panes_orchestrator::service::ports::*;

/// 从 Tauri 托管状态构造惰性解析器（原 `Late::from_tauri` / `LateServices::from_tauri`
/// 固有方法；`Late` / `LateServices` 宿主无关，Tauri 构造改成扩展 trait，调用写法不变）。
pub(crate) trait FromTauri {
    fn from_tauri(app: &AppHandle) -> Self;
}

/// [`OrchestratorUi`] 的 Tauri 实现。
pub(crate) struct TauriUi {
    app: AppHandle,
    pending_queries: PendingQueryMap,
    ccchan: Arc<CCChanService>,
}

impl TauriUi {
    pub(crate) fn new(
        app: AppHandle,
        pending_queries: PendingQueryMap,
        ccchan: Arc<CCChanService>,
    ) -> Self {
        Self {
            app,
            pending_queries,
            ccchan,
        }
    }
}

impl OrchestratorUi for TauriUi {
    fn emit_json(&self, event: &str, payload_json: String) -> std::result::Result<(), String> {
        self.app
            .emit_str(event, payload_json)
            .map_err(|error| error.to_string())
    }

    fn emit_json_to(
        &self,
        target: &str,
        event: &str,
        payload_json: String,
    ) -> std::result::Result<(), String> {
        self.app
            .emit_str_to(target, event, payload_json)
            .map_err(|error| error.to_string())
    }

    fn pending_queries(&self) -> &PendingQueryMap {
        &self.pending_queries
    }

    fn ccchan_say(&self, text: String, duration_ms: u64) -> std::result::Result<(), String> {
        self.ccchan
            .say(&self.app, text, duration_ms)
            .map_err(|error| error.to_string())
    }

    fn emits_allowed(&self) -> bool {
        crate::webview_reliability::webview_emits_allowed()
    }
}

/// [`OrchestratorNotifier`] 的 Tauri 实现。
pub(crate) struct TauriNotifier {
    app: AppHandle,
    notifications: Arc<NotificationService>,
    settings: Arc<SettingsService>,
}

impl TauriNotifier {
    pub(crate) fn new(
        app: AppHandle,
        notifications: Arc<NotificationService>,
        settings: Arc<SettingsService>,
    ) -> Self {
        Self {
            app,
            notifications,
            settings,
        }
    }
}

impl OrchestratorNotifier for TauriNotifier {
    fn trigger(
        &self,
        request: NotificationRequest,
    ) -> std::result::Result<NotificationTriggerResult, String> {
        self.notifications
            .trigger(&self.app, &self.settings, request)
    }

    fn turn_end(
        &self,
        session_id: &str,
        turn_seq: u64,
        summary: Option<&str>,
        group_key: Option<String>,
    ) {
        self.notifications.notify_turn_end(
            &self.app,
            &self.settings,
            session_id,
            turn_seq,
            summary,
            group_key,
        );
    }

    fn waiting_input(&self, session_id: &str, group_key: Option<String>) {
        self.notifications
            .notify_waiting_input(&self.app, &self.settings, session_id, group_key);
    }

    fn error(&self, session_id: &str, error_type: Option<&str>, group_key: Option<String>) {
        self.notifications.notify_error(
            &self.app,
            &self.settings,
            session_id,
            error_type,
            group_key,
        );
    }

    fn session_exited(&self, session_id: &str, exit_code: i32, group_key: Option<String>) {
        self.notifications.notify_session_exited(
            &self.app,
            &self.settings,
            session_id,
            exit_code,
            group_key,
        );
    }

    fn slow_tool(
        &self,
        session_id: &str,
        tool_name: &str,
        tool_use_id: Option<&str>,
        seconds: u64,
        group_key: Option<String>,
    ) {
        self.notifications.notify_slow_tool(
            &self.app,
            &self.settings,
            session_id,
            tool_name,
            tool_use_id,
            seconds,
            group_key,
        );
    }
}

impl<T: Send + Sync + 'static> FromTauri for Late<T> {
    /// 从 Tauri 托管状态解析（`try_state::<Arc<T>>`），每次调用现查。
    fn from_tauri(app: &AppHandle) -> Self {
        let app = app.clone();
        Self::new(move || {
            app.try_state::<Arc<T>>()
                .map(|shared| shared.inner().clone())
        })
    }
}
impl FromTauri for LateServices {
    fn from_tauri(app: &AppHandle) -> Self {
        Self {
            workflow: Late::from_tauri(app),
            bot_names: Late::<crate::services::BotService>::from_tauri(app)
                .erased(|bots| bots as Arc<dyn host_ports::BotNameLookup>),
            acp_chat: Late::<crate::services::AcpChatService>::from_tauri(app)
                .erased(|chats| chats as Arc<dyn host_ports::AgentChatTitles>),
            transfer: Late::from_tauri(app),
            device_tokens: Late::from_tauri(app),
            github_cli: Late::from_tauri(app),
            cursor_bridge_hub: Late::from_tauri(app),
            notify_popup: Late::<crate::services::NotifyPopupService>::from_tauri(app)
                .erased(|popup| popup as Arc<dyn host_ports::TurnClock>),
            heavy_command_recorder: Late::<crate::services::HeavyCommandRecorder>::from_tauri(app)
                .erased(|recorder| recorder as Arc<dyn host_ports::HookCommandRecorder>),
            session_index: Late::from_tauri(app),
            mcp_hub: Late::from_tauri(app),
            workbench: Late::from_tauri(app),
            orchestration_lease: Late::from_tauri(app),
        }
    }
}

/// 只给桌面工具（`create_bot` / `update_bot` / `get_bot`、`list_contacts` / `message_contact`）
/// 与组合根（重负载门禁）用的 src-tauri 服务解析器（docs/123 S6 第二片）。不进 `LateServices`，
/// 而是放进 `AppState.host`（[`host_ports::HostExtensions`]）由桌面代码自己取；解析时机与
/// 原来相同（每次现查、不缓存）。
#[derive(Clone)]
pub(crate) struct DesktopLateServices {
    pub(crate) bots: Late<crate::services::BotService>,
    pub(crate) bot_mesh: Late<crate::services::BotMeshService>,
    pub(crate) heavy_job_gate: Late<crate::services::HeavyJobGateState>,
}

impl DesktopLateServices {
    pub(crate) fn from_tauri(app: &AppHandle) -> Self {
        Self {
            bots: Late::from_tauri(app),
            bot_mesh: Late::from_tauri(app),
            heavy_job_gate: Late::from_tauri(app),
        }
    }

    /// 桌面工具取解析器：`AppState.host` 里没放（非桌面宿主）时为 `None`，按「服务未就绪」处理。
    pub(crate) fn of(state: &AppState) -> Option<&Self> {
        state.host.get::<Self>()
    }
}

// ---- src-tauri 服务对窄端口的实现（只转发，不改语义）----

impl host_ports::BotNameLookup for crate::services::BotService {
    fn bot_name(&self, bot_id: &str) -> Option<String> {
        crate::services::BotService::get(self, bot_id)
            .ok()
            .map(|bot| bot.name)
    }
}

impl host_ports::AgentChatTitles for crate::services::AcpChatService {
    fn chat_title<'a>(&'a self, chat_id: &'a str) -> host_ports::PortFuture<'a, Option<String>> {
        Box::pin(crate::services::AcpChatService::chat_title(self, chat_id))
    }
}

impl host_ports::TurnClock for crate::services::NotifyPopupService {
    fn note_transition(&self, session_id: &str, from_continues_turn: bool, to_busy: bool) {
        crate::services::NotifyPopupService::note_transition(
            self,
            session_id,
            from_continues_turn,
            to_busy,
        );
    }

    fn forget_session(&self, session_id: &str) {
        crate::services::NotifyPopupService::forget_session(self, session_id);
    }
}

impl host_ports::HookCommandRecorder for crate::services::HeavyCommandRecorder {
    fn record_hook_event(
        &self,
        session_id: &str,
        event: &cc_cli_adapters::CcPaneEvent,
        payload: &serde_json::Value,
    ) {
        crate::services::HeavyCommandRecorder::record_hook_event(self, session_id, event, payload);
    }
}

#[cfg(test)]
#[path = "ports_contract_tests.rs"]
mod contract_tests;
#[cfg(test)]
#[path = "ports_tests.rs"]
mod tests;
