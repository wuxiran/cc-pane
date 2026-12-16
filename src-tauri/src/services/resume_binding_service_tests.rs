use super::{
    expected_cli_for_uuid, is_launch_failure_warning, upsert_missing_row, uuid_version_mismatch,
    LaunchFailurePayload, ResumeIdDetectedPayload, UpsertOutcome,
};

/// 与 terminal_service pty-wait 线程 emit 的 `nativeCliMissing` JSON 对应；
/// 字段名对不上就会静默丢失落库（docs/45 形态）。
#[test]
fn native_cli_missing_payload_contract() {
    let raw = serde_json::json!({
        "kind": "nativeCliMissing",
        "sessionId": "pty-1",
        "launchId": "proj-1",
        "cliTool": "claude",
        "missingCli": "claude",
        "runtimeKind": "wsl",
        "wslDistro": "Ubuntu",
        "exitCode": 1,
        "reason": "native-cli-missing",
        "issuedResumeId": "6a76e4f5-7d54-436a-b29e-29285aa19b8b",
        "fixHint": "npm i -g @anthropic-ai/claude-code",
    });
    assert!(is_launch_failure_warning(&raw));
    assert!(!is_launch_failure_warning(
        &serde_json::json!({ "kind": "profileMismatch" })
    ));
    let payload: LaunchFailurePayload = serde_json::from_value(raw).unwrap();
    assert_eq!(payload.session_id, "pty-1");
    assert_eq!(payload.launch_id.as_deref(), Some("proj-1"));
    assert_eq!(
        payload.issued_resume_id.as_deref(),
        Some("6a76e4f5-7d54-436a-b29e-29285aa19b8b")
    );
    assert_eq!(payload.exit_code, Some(1));
    assert_eq!(
        payload.fix_hint.as_deref(),
        Some("npm i -g @anthropic-ai/claude-code")
    );
    // 旧 daemon 不带新字段也要能解析（只有 kind + sessionId 是必填）
    let minimal: LaunchFailurePayload = serde_json::from_value(
        serde_json::json!({ "kind": "nativeCliMissing", "sessionId": "pty-2" }),
    )
    .unwrap();
    assert!(minimal.issued_resume_id.is_none());
}
use cc_panes_core::repository::{Database, HistoryRepository};
use cc_panes_core::services::{should_replace_source, LaunchHistoryService};
use std::sync::Arc;

// bind_resume_id 依赖运行中的 tauri AppHandle，无法脱离应用构造；
// 这里覆盖事件载荷的反序列化契约（与 terminal_service emit 的 JSON 对应），
// 以及不依赖 AppHandle 的建行兜底 upsert_missing_row。

fn service() -> Arc<LaunchHistoryService> {
    // new_in_memory 是 cc-panes-core 的 cfg(test) 内部入口，跨 crate 不可见；
    // src-tauri 侧测试统一用 new_fallback（同为内存库），与 orchestrator_service 测试一致。
    let db = Arc::new(Database::new_fallback().expect("fallback database"));
    Arc::new(LaunchHistoryService::new(Arc::new(HistoryRepository::new(
        db,
    ))))
}

fn payload(launch_id: Option<&str>, project_path: Option<&str>) -> ResumeIdDetectedPayload {
    ResumeIdDetectedPayload {
        session_id: "pty-restore".into(),
        resume_session_id: "0199aa11-2233-7444-8555-666677778888".into(),
        source: "osc-title".into(),
        cli_tool: Some("codex".into()),
        runtime_kind: Some("wsl".into()),
        launch_id: launch_id.map(Into::into),
        project_path: project_path.map(Into::into),
        workspace_path: None,
        wsl_distro: Some("Ubuntu".into()),
    }
}

/// 恢复路径的核心回归：行不存在时必须建行，否则该会话下次重启就没有 resumeId。
#[test]
fn upsert_creates_row_when_none_exists_and_records_source() {
    let svc = service();
    assert!(
        svc.find_by_pty_session_id("pty-restore")
            .expect("find")
            .is_none(),
        "前置：库里本来没有这条 PTY 的行"
    );

    let UpsertOutcome::Created(upserted) =
        upsert_missing_row(&svc, &payload(Some("proj-restore"), Some("D:/repo/app")))
    else {
        panic!("应建出行");
    };

    let record = svc
        .find_by_pty_session_id("pty-restore")
        .expect("find")
        .expect("行已存在");
    assert_eq!(record.id, upserted.record_id);
    assert_eq!(
        record.resume_session_id.as_deref(),
        Some("0199aa11-2233-7444-8555-666677778888")
    );
    // resume_source 必须补写：留空会让后到的低优先级来源覆盖掉它
    assert_eq!(record.resume_source.as_deref(), Some("osc-title"));
    assert_eq!(record.project_name, "app");
    assert_eq!(record.cli_tool, "codex");
}

/// launch_id 是 launch_history.project_id（NOT NULL），缺了不能拿占位值硬凑。
#[test]
fn upsert_skips_when_launch_id_missing() {
    let svc = service();
    assert!(matches!(
        upsert_missing_row(&svc, &payload(None, Some("D:/repo/app"))),
        UpsertOutcome::Skipped
    ));
    assert!(svc
        .find_by_pty_session_id("pty-restore")
        .expect("find")
        .is_none());
}

/// project_path 同为 NOT NULL；缺了建出来的行会指向错误目录，宁可不建。
#[test]
fn upsert_skips_when_project_path_missing() {
    let svc = service();
    assert!(matches!(
        upsert_missing_row(&svc, &payload(Some("proj-restore"), None)),
        UpsertOutcome::Skipped
    ));
    assert!(svc
        .find_by_pty_session_id("pty-restore")
        .expect("find")
        .is_none());
}

/// launch id 的最新行被别的 PTY 占着 = 前端复用了旧 launchId（docs/86 缺口 A
/// 的结构错误信号）。必须分型为 RowOccupied（调用方进二次窗），不能与普通
/// 失败混为 Skipped，也绝不能改动被占的那行。
#[test]
fn upsert_reports_row_occupied_when_launch_id_bound_to_other_pty() {
    let svc = service();
    let mut first = payload(Some("launch-occupied"), Some("D:/repo/app"));
    first.session_id = "pty-old".into();
    assert!(matches!(
        upsert_missing_row(&svc, &first),
        UpsertOutcome::Created(_)
    ));

    let mut second = payload(Some("launch-occupied"), Some("D:/repo/app"));
    second.session_id = "pty-new".into();
    second.resume_session_id = "0199bb22-3344-7555-8666-777788889999".into();
    assert!(matches!(
        upsert_missing_row(&svc, &second),
        UpsertOutcome::RowOccupied
    ));

    let record = svc
        .find_by_launch_id("launch-occupied")
        .expect("find")
        .expect("row");
    assert_eq!(record.pty_session_id.as_deref(), Some("pty-old"));
    assert_eq!(
        record.resume_session_id.as_deref(),
        Some("0199aa11-2233-7444-8555-666677778888")
    );
}

#[test]
fn payload_deserializes_full_camel_case_event() {
    let json = r#"{
            "sessionId": "pty-1",
            "resumeSessionId": "resume-abc",
            "source": "issued",
            "cliTool": "claude",
            "runtimeKind": "wsl",
            "launchId": "launch-42",
            "projectPath": "C:/proj",
            "workspacePath": "C:/ws",
            "wslDistro": "Ubuntu"
        }"#;
    let payload: ResumeIdDetectedPayload = serde_json::from_str(json).expect("deserialize");
    assert_eq!(payload.session_id, "pty-1");
    assert_eq!(payload.resume_session_id, "resume-abc");
    assert_eq!(payload.source, "issued");
    assert_eq!(payload.cli_tool.as_deref(), Some("claude"));
    assert_eq!(payload.runtime_kind.as_deref(), Some("wsl"));
    assert_eq!(payload.launch_id.as_deref(), Some("launch-42"));
    assert_eq!(payload.project_path.as_deref(), Some("C:/proj"));
    assert_eq!(payload.workspace_path.as_deref(), Some("C:/ws"));
    assert_eq!(payload.wsl_distro.as_deref(), Some("Ubuntu"));
}

#[test]
fn payload_defaults_optional_fields_to_none() {
    let json = r#"{
            "sessionId": "pty-2",
            "resumeSessionId": "resume-def",
            "source": "osc-title"
        }"#;
    let payload: ResumeIdDetectedPayload = serde_json::from_str(json).expect("deserialize");
    assert_eq!(payload.session_id, "pty-2");
    assert_eq!(payload.source, "osc-title");
    assert!(payload.cli_tool.is_none());
    assert!(payload.runtime_kind.is_none());
    assert!(payload.launch_id.is_none());
    assert!(payload.project_path.is_none());
    assert!(payload.workspace_path.is_none());
    assert!(payload.wsl_distro.is_none());
}

#[test]
fn payload_rejects_missing_required_fields_and_snake_case_keys() {
    // 缺 resumeSessionId
    let missing = r#"{"sessionId": "pty-3", "source": "issued"}"#;
    assert!(serde_json::from_str::<ResumeIdDetectedPayload>(missing).is_err());

    // 事件契约是 camelCase，snake_case 键不被接受
    let snake = r#"{"session_id": "pty-4", "resume_session_id": "r", "source": "issued"}"#;
    assert!(serde_json::from_str::<ResumeIdDetectedPayload>(snake).is_err());
}

#[test]
fn uuid_version_is_only_a_cli_sanity_signal() {
    const V7: &str = "019f9057-c7cf-7f73-9fa9-44ae21234567";
    const V4: &str = "7a1e2f64-6168-4cb2-9308-9adf0e2d91df";
    assert_eq!(uuid_version_mismatch(V7, "codex"), None);
    assert_eq!(uuid_version_mismatch(V4, "codex"), Some((7, 4)));
    // 预发号统一是 v4，Grok 与 Claude 同样不该告警。
    for issued in ["claude", "grok"] {
        assert_eq!(uuid_version_mismatch(V4, issued), None);
        assert_eq!(uuid_version_mismatch(V7, issued), Some((4, 7)));
    }
    assert_eq!(uuid_version_mismatch(V4, "cursor"), None);
    assert_eq!(uuid_version_mismatch("not-a-uuid", "codex"), None);

    assert_eq!(expected_cli_for_uuid(V7), Some("codex"));
    assert_eq!(expected_cli_for_uuid(V4), Some("claude"));
    assert_eq!(expected_cli_for_uuid("not-a-uuid"), None);
}

#[test]
fn osc_title_has_priority_over_rollout_scan() {
    assert!(should_replace_source(Some("rollout-scan"), "osc-title"));
    assert!(!should_replace_source(Some("osc-title"), "rollout-scan"));
    assert!(should_replace_source(None, "rollout-scan"));
}

#[test]
fn fallback_cannot_replace_issued_with_rollout_scan() {
    let svc = service();
    let seeded = payload(Some("launch-priority"), Some("D:/repo/app"));
    let mut issued = seeded.clone();
    issued.source = "issued".into();
    issued.resume_session_id = "7a1e2f64-6168-4cb2-9308-9adf0e2d91df".into();
    issued.cli_tool = Some("claude".into());
    assert!(matches!(
        upsert_missing_row(&svc, &issued),
        UpsertOutcome::Created(_)
    ));

    let mut rollout = issued.clone();
    rollout.source = "rollout-scan".into();
    rollout.resume_session_id = "other-resume-id".into();
    let UpsertOutcome::Created(retained) = upsert_missing_row(&svc, &rollout) else {
        panic!("same row remains selected");
    };
    assert_eq!(retained.resume_session_id, issued.resume_session_id);
    assert_eq!(retained.resume_source.as_deref(), Some("issued"));

    let record = svc
        .find_by_launch_id("launch-priority")
        .expect("find")
        .expect("row");
    assert_eq!(
        record.resume_session_id.as_deref(),
        Some(issued.resume_session_id.as_str())
    );
    assert_eq!(record.resume_source.as_deref(), Some("issued"));
}

#[test]
fn fallback_rejects_cli_conflict_without_mutating_row() {
    let svc = service();
    let mut claude = payload(Some("launch-cli-conflict"), Some("D:/repo/app"));
    claude.source = "issued".into();
    claude.resume_session_id = "7a1e2f64-6168-4cb2-9308-9adf0e2d91df".into();
    claude.cli_tool = Some("claude".into());
    assert!(matches!(
        upsert_missing_row(&svc, &claude),
        UpsertOutcome::Created(_)
    ));

    let mut codex = claude.clone();
    codex.cli_tool = Some("codex".into());
    codex.resume_session_id = "019f9057-c7cf-7f73-9fa9-44ae21234567".into();
    assert!(matches!(
        upsert_missing_row(&svc, &codex),
        UpsertOutcome::Skipped
    ));

    let record = svc
        .find_by_launch_id("launch-cli-conflict")
        .expect("find")
        .expect("row");
    assert_eq!(record.cli_tool, "claude");
    assert_eq!(
        record.resume_session_id.as_deref(),
        Some(claude.resume_session_id.as_str())
    );
}
