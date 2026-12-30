use super::policy::{Candidate, CandidateKind, ChatRef};
use super::watcher::PushEventKind;
use super::{apns, candidate_text, compose, notification_title, transfer_notification};

#[test]
fn worker_bubble_text_names_the_master() {
    let bubble = Candidate {
        session_id: "m".into(),
        kind: CandidateKind::Workers {
            failed: false,
            count: 2,
        },
        chat: None,
    };
    assert_eq!(
        candidate_text(&bubble, "cc-pane · claude"),
        (
            "编排 · cc-pane · claude".to_string(),
            "2 个 worker 等你处理".to_string(),
            "waiting"
        )
    );
    let own = Candidate {
        session_id: "s".into(),
        kind: CandidateKind::Own(PushEventKind::TurnFinished),
        chat: None,
    };
    assert_eq!(candidate_text(&own, "x").1, "做完了");
}

#[test]
fn transfer_notification_text_and_fields() {
    use cc_panes_core::models::transfer::{TransferDirection, TransferRecord, TransferSender};
    let record = TransferRecord {
        id: "t-9".into(),
        direction: TransferDirection::ToPhone,
        file_name: "report.pdf".into(),
        size: 2048,
        mime_type: "application/pdf".into(),
        path: "/tmp/report.pdf".into(),
        note: Some("周报".into()),
        sender: TransferSender::Agent,
        sender_label: None,
        target_device_id: None,
        source_device_id: None,
        session_id: None,
        created_at: 0,
        expires_at: 1,
        source_mtime: None,
        delivered_to: vec![],
        pushed_at: None,
    };
    let n = transfer_notification(&record, Some("mac-mini"), Some("inst".into()));
    assert_eq!(n.title, "mac-mini 发来文件");
    assert_eq!(n.body, "report.pdf · 2.0 KB\n周报");
    assert!(n.session_id.is_empty());
    assert!(n.content_available);
    let extra = n.extra.unwrap();
    assert_eq!(extra["type"], "transfer");
    assert_eq!(extra["transferId"], "t-9");
    assert_eq!(
        transfer_notification(&record, None, None).title,
        "电脑 发来文件"
    );
}

#[test]
fn title_prefers_project_and_cli() {
    assert_eq!(
        notification_title(Some("cc-pane"), Some("claude")),
        "cc-pane · claude"
    );
    assert_eq!(notification_title(Some("cc-pane"), Some(" ")), "cc-pane");
    assert_eq!(notification_title(None, None), "CC-Panes 会话");
}

#[test]
fn chat_payload_keeps_session_keys_and_adds_chat_fields() {
    let mut chat = Candidate {
        session_id: "mobile-1".into(),
        kind: CandidateKind::Own(PushEventKind::NeedsApproval),
        chat: Some(ChatRef {
            engine_id: "claude".into(),
            acp_session_id: None,
            title: "修推送 · Claude".into(),
        }),
    };
    let notification = compose(&chat, 1, "修推送 · Claude", Some("inst".into()));
    let payload = apns::build_payload(&notification);
    assert_eq!(payload["aps"]["alert"]["title"], "修推送 · Claude");
    assert_eq!(payload["aps"]["alert"]["body"], "需要你审批");
    assert_eq!(payload["aps"]["thread-id"], "mobile-1");
    assert_eq!(payload["sessionId"], "mobile-1");
    assert_eq!(payload["kind"], "waiting");
    assert_eq!(payload["computerInstanceId"], "inst");
    assert_eq!(payload["type"], "chat");
    assert_eq!(payload["chatId"], "mobile-1");
    assert_eq!(payload["engineId"], "claude");
    assert_eq!(apns::collapse_id(&notification), "mobile-1:waiting");

    chat.kind = CandidateKind::Own(PushEventKind::NeedsAnswer);
    let summary = compose(&chat, 3, "修推送 · Claude", None);
    assert_eq!(summary.title, "3 个会话有更新");
    assert_eq!(summary.body, "修推送 · Claude：有问题等你回答");
    assert_eq!(summary.extra.unwrap()["chatId"], "mobile-1");

    // 终端会话的负载不变
    chat.chat = None;
    assert!(compose(&chat, 1, "x", None).extra.is_none());
}
