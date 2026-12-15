//! Bot 管理的 MCP 面：`create_bot` / `update_bot` / `get_bot`（只在 `/mcp-full`，走 ctl）。
//!
//! 权限边界：
//! - 远程设置（`remoteShared` / `remotePolicy` / `remoteAllowKinds`）与本地自动放行
//!   （`autoApproveKinds`）**不经 MCP 设置**：新建时固定为最保守值（不共享、ask_origin、
//!   空放行），更新时一律以磁盘为准。放宽只能在桌面 UI 做——否则 agent 可以造一个
//!   全放行的 Bot 再给它发消息，绕过人工审批。参数结构 `deny_unknown_fields`，
//!   传了这些字段直接报错而不是静默忽略。
//! - 不开放删除：Bot 没有可逆的归档，删除会连家目录一起清掉（CLAUDE.md「给 MCP 开放
//!   删除前先问能不能换成可逆操作」），继续只留在 UI。
use super::*;
use crate::services::BotService;
use cc_panes_orchestrator::bot_operations as ops;
pub(super) use cc_panes_orchestrator::service::bot_tools::{
    McpCreateBotParams, McpGetBotParams, McpUpdateBotParams,
};
#[cfg(test)]
pub(super) use ops::create_draft;

fn bot_service(state: &AppState) -> Option<Arc<BotService>> {
    ports::DesktopLateServices::of(state)?.bots.get()
}

pub(super) async fn create_bot(state: &AppState, params: McpCreateBotParams) -> String {
    ops::create_bot(bot_service(state), params, || {
        emit_bots_changed(state.ui.as_ref())
    })
    .await
}

pub(super) async fn update_bot(
    state: &AppState,
    params: McpUpdateBotParams,
    caller_bot: Option<&str>,
) -> String {
    ops::update_bot(
        bot_service(state),
        params,
        || emit_bots_changed(state.ui.as_ref()),
        caller_bot,
    )
    .await
}

pub(super) fn get_bot(state: &AppState, params: McpGetBotParams) -> String {
    ops::get_bot(bot_service(state), params)
}

/// 经端口发 `bots-changed`；门控、事件名、payload、忽略错误都由
/// `bot_service::emit_changed_via`（与 `bot_service::emit_changed` 同一份）决定。
pub(super) fn emit_bots_changed(ui: &dyn ports::OrchestratorUi) {
    crate::services::bot_service::emit_changed_via(|event, payload| ui.emit(event, payload));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::{bot_mesh::RemotePolicy, Bot};
    use ops::{apply_update, resets_own_thread};

    fn existing() -> Bot {
        let mut bot = create_draft(
            serde_json::from_value(serde_json::json!({"name": "Alice", "engineId": "claude"}))
                .unwrap(),
        )
        .unwrap();
        bot.id = "b1".into();
        // 用户在桌面 UI 里放宽过的权限。
        bot.remote_shared = true;
        bot.remote_policy = RemotePolicy::Full;
        bot.remote_allow_kinds = vec!["execute".into()];
        bot.auto_approve_kinds = vec!["*".into()];
        bot
    }

    #[test]
    fn create_locks_permission_fields_to_most_conservative() {
        let params: McpCreateBotParams = serde_json::from_value(serde_json::json!({
            "name": "Helper", "engineId": " codex ", "persona": "be nice", "avatar": " 🤖 "
        }))
        .unwrap();
        let bot = create_draft(params).unwrap();
        assert!(bot.id.is_empty(), "id is assigned by BotService::save");
        assert_eq!(bot.engine_id, "codex");
        assert_eq!(bot.avatar, "🤖");
        assert!(!bot.remote_shared);
        assert_eq!(bot.remote_policy, RemotePolicy::AskOrigin);
        assert!(bot.remote_allow_kinds.is_empty());
        assert!(bot.auto_approve_kinds.is_empty());
        assert!(!bot.auto_created);
    }

    #[test]
    fn params_reject_permission_fields_instead_of_ignoring_them() {
        for field in [
            "remotePolicy",
            "remoteShared",
            "remoteAllowKinds",
            "autoApproveKinds",
        ] {
            let mut create = serde_json::json!({"name": "x", "engineId": "claude"});
            create[field] = serde_json::json!("full");
            assert!(
                serde_json::from_value::<McpCreateBotParams>(create).is_err(),
                "create_bot must reject {field}"
            );
            let mut update = serde_json::json!({"bot": "b1"});
            update[field] = serde_json::json!(true);
            assert!(
                serde_json::from_value::<McpUpdateBotParams>(update).is_err(),
                "update_bot must reject {field}"
            );
        }
    }

    #[test]
    fn update_keeps_permission_fields_from_disk() {
        let existing = existing();
        let params: McpUpdateBotParams = serde_json::from_value(serde_json::json!({
            "bot": "b1", "name": "Alice 2", "persona": "new", "cwd": "  ", "petId": ""
        }))
        .unwrap();
        let bot = apply_update(&existing, params).unwrap();
        assert_eq!(bot.name, "Alice 2");
        assert_eq!(bot.persona, "new");
        assert_eq!(bot.cwd, None, "blank cwd moves the bot back home");
        assert!(bot.remote_shared);
        assert_eq!(bot.remote_policy, RemotePolicy::Full);
        assert_eq!(bot.remote_allow_kinds, vec!["execute".to_string()]);
        assert_eq!(bot.auto_approve_kinds, vec!["*".to_string()]);
    }

    #[test]
    fn cosmetic_fields_are_bounded() {
        let params: McpCreateBotParams = serde_json::from_value(serde_json::json!({
            "name": "x", "engineId": "claude", "avatar": "a".repeat(17)
        }))
        .unwrap();
        assert!(create_draft(params).is_err());
        let params: McpUpdateBotParams = serde_json::from_value(serde_json::json!({
            "bot": "b1", "color": "c".repeat(33)
        }))
        .unwrap();
        assert!(apply_update(&existing(), params).is_err());
    }

    #[test]
    fn bot_cannot_reset_its_own_thread() {
        let existing = existing();
        let mut draft = existing.clone();
        draft.engine_id = "codex".into();
        assert!(resets_own_thread(Some("b1"), &existing, &draft));
        assert!(!resets_own_thread(Some("other"), &existing, &draft));
        assert!(!resets_own_thread(None, &existing, &draft));
        let mut persona_only = existing.clone();
        persona_only.persona = "changed".into();
        assert!(!resets_own_thread(Some("b1"), &existing, &persona_only));
    }

    #[tokio::test]
    async fn saved_bot_from_mcp_draft_stays_private_and_update_cannot_widen() {
        use crate::services::AcpChatService;
        use cc_panes_core::utils::AppPaths;

        let temp = tempfile::tempdir().unwrap();
        let data = temp.path().to_string_lossy().into_owned();
        let acp = Arc::new(AcpChatService::new(temp.path().join("agent-chats")));
        let service = BotService::new(
            temp.path().join("bots"),
            acp,
            Arc::new(AppPaths::with_config_dir(
                temp.path().join("config"),
                Some(data),
            )),
        );

        let bad_cwd: McpCreateBotParams = serde_json::from_value(serde_json::json!({
            "name": "x", "engineId": "claude", "cwd": temp.path().join("missing")
        }))
        .unwrap();
        let error = service
            .save(create_draft(bad_cwd).unwrap())
            .await
            .unwrap_err();
        assert_eq!(error.code(), Some("BOT_CWD_INVALID"));

        let bad_engine: McpCreateBotParams =
            serde_json::from_value(serde_json::json!({"name": "x", "engineId": "nope"})).unwrap();
        let error = service
            .save(create_draft(bad_engine).unwrap())
            .await
            .unwrap_err();
        assert_eq!(error.code(), Some("ACP_ENGINE_UNKNOWN"));
        assert!(service.engine_ids().iter().any(|id| id == "claude"));

        let params: McpCreateBotParams =
            serde_json::from_value(serde_json::json!({"name": "Helper", "engineId": "claude"}))
                .unwrap();
        let created = service.save(create_draft(params).unwrap()).await.unwrap();
        assert!(!created.id.is_empty());
        assert!(!created.remote_shared);
        assert_eq!(created.remote_policy, RemotePolicy::AskOrigin);

        let found = service.find("helper").unwrap();
        let params: McpUpdateBotParams =
            serde_json::from_value(serde_json::json!({"bot": "helper", "persona": "p"})).unwrap();
        let updated = service
            .save(apply_update(&found, params).unwrap())
            .await
            .unwrap();
        assert_eq!(updated.persona, "p");
        assert!(!updated.remote_shared);
        assert_eq!(updated.remote_policy, RemotePolicy::AskOrigin);
        assert!(updated.auto_approve_kinds.is_empty());
    }
}
