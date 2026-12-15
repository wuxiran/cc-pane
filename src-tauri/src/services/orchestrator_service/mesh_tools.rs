//! Bot 组网的 MCP 面（docs/112 §5.4）：`list_contacts` / `message_contact`。
//!
//! 调用方是 Bot 时（MCP 地址带 `acpChatId=bot-<id>`），它正在服务的远程消息的
//! traceId / hops 会接力下去，bot→bot→bot 的环被 hops≤3 与 traceId 去重截断。
use super::*;
use cc_panes_orchestrator::bot_operations as ops;
pub(super) use cc_panes_orchestrator::service::mesh_tools::{
    McpListContactsParams, McpMessageContactParams,
};

fn mesh(state: &AppState) -> Option<Arc<cc_panes_core::services::BotMeshService>> {
    ports::DesktopLateServices::of(state)?
        .bot_mesh
        .get()
        .map(|desktop| desktop.shared())
}

pub(super) async fn list_contacts(state: &AppState, params: McpListContactsParams) -> String {
    ops::list_contacts(mesh(state), params).await
}

pub(super) async fn message_contact(
    state: &AppState,
    params: McpMessageContactParams,
    caller_bot: Option<String>,
) -> String {
    ops::message_contact(mesh(state), params, caller_bot).await
}

#[cfg(test)]
mod tests {
    use super::ops::resolve_contact;
    use crate::services::bot_mesh::{ContactGroup, ContactsView, SharedBot};

    fn bot(id: &str, name: &str) -> SharedBot {
        serde_json::from_value(serde_json::json!({
            "id": id, "name": name, "avatar": "", "color": "", "engineId": "claude",
            "personaSummary": "", "status": "idle", "remotePolicy": "ask_origin", "chatId": format!("bot-{id}")
        }))
        .unwrap()
    }

    fn group(device_id: &str, name: &str, local: bool, bots: Vec<SharedBot>) -> ContactGroup {
        ContactGroup {
            device_id: device_id.into(),
            name: name.into(),
            local,
            status: "online".into(),
            online: true,
            error: None,
            address: None,
            instance_id: None,
            last_seen_at: None,
            bots,
        }
    }

    #[test]
    fn resolves_by_device_and_bot_name() {
        let contacts = ContactsView {
            instance_id: None,
            device_name: "me".into(),
            groups: vec![
                group("local", "me", true, vec![bot("a", "Alice")]),
                group("dev-1", "Studio", false, vec![bot("b", "Bob")]),
            ],
        };
        assert_eq!(
            resolve_contact(&contacts, None, "alice").unwrap(),
            ("local".into(), "a".into())
        );
        assert_eq!(
            resolve_contact(&contacts, Some("studio"), "Bob").unwrap(),
            ("dev-1".into(), "b".into())
        );
        assert_eq!(
            resolve_contact(&contacts, Some("dev-1"), "b").unwrap(),
            ("dev-1".into(), "b".into())
        );
        assert!(resolve_contact(&contacts, Some("nowhere"), "b").is_err());
        assert!(resolve_contact(&contacts, None, "Bob").is_err());
    }
}
