use super::*;
use crate::repository::Database;

fn service() -> LaunchHistoryService {
    let db = Arc::new(Database::new_in_memory().expect("in-memory db"));
    LaunchHistoryService::new(Arc::new(HistoryRepository::new(db)))
}

/// 以最少参数添加一条记录
fn add_record(svc: &LaunchHistoryService, project_id: &str, project_path: &str) -> i64 {
    svc.add(
        project_id,
        "proj",
        project_path,
        "claude",
        "local",
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
    )
    .expect("add record")
}

#[test]
fn add_then_list_returns_record_with_defaults() {
    let svc = service();
    let id = add_record(&svc, "p1", "D:\\work\\proj");
    assert!(id > 0);

    let records = svc.list(10).expect("list ok");
    assert_eq!(records.len(), 1);
    let rec = &records[0];
    assert_eq!(rec.id, id);
    assert_eq!(rec.project_id, "p1");
    assert_eq!(rec.cli_tool, "claude");
    assert_eq!(rec.runtime_kind, "local");
    assert!(rec.pty_session_id.is_none());
    assert!(rec.resume_session_id.is_none());
}

#[test]
fn add_preserves_provider_and_model_ids() {
    let svc = service();

    svc.add(
        "launch-model-a",
        "proj",
        "/tmp/proj",
        "claude",
        "local",
        None,
        None,
        None,
        None,
        Some("provider-a"),
        None,
        Some("claude-sonnet-4-5"),
        None,
        None,
        None,
    )
    .expect("add record");

    let record = &svc.list(1).expect("list ok")[0];
    assert_eq!(record.provider_id.as_deref(), Some("provider-a"));
    assert_eq!(record.model_id.as_deref(), Some("claude-sonnet-4-5"));
}

#[test]
fn add_rejects_invalid_model_ids_without_persisting() {
    let invalid_model_ids = ["x".repeat(257), "model\nid".to_string()];

    for (index, model_id) in invalid_model_ids.iter().enumerate() {
        let svc = service();
        let result = svc.add(
            &format!("launch-invalid-model-{index}"),
            "proj",
            "/tmp/proj",
            "claude",
            "local",
            None,
            None,
            None,
            None,
            Some("provider-a"),
            None,
            Some(model_id),
            None,
            None,
            None,
        );

        assert!(result.is_err(), "model id should be rejected: {model_id:?}");
        assert!(svc.list(1).expect("list history").is_empty());
    }
}

#[test]
fn bind_pty_session_persists_provider_id_on_existing_launch() {
    let svc = service();

    // 先 add 一条带默认值的 launch 行（provider_id 留空）
    let launch_id = add_record(&svc, "p-bind-provider", "/tmp/proj");
    let before = &svc.list(10).expect("list")[0];
    assert_eq!(before.id, launch_id);
    assert!(before.provider_id.is_none());
    assert!(before.pty_session_id.is_none());

    // PTY 出生后 bind 上来，**关键**：bind 路径必须把 provider_id 写进去
    let bound = svc
        .bind_pty_session(
            "p-bind-provider",
            "pty-123",
            "claude",
            Some("claude-sonnet-4-5"),
            Some("provider-z"),
            None,
        )
        .expect("bind ok")
        .expect("matched a launch row");
    assert_eq!(bound, launch_id);

    let after = &svc.list(10).expect("list")[0];
    assert_eq!(after.pty_session_id.as_deref(), Some("pty-123"));
    assert_eq!(
        after.provider_id.as_deref(),
        Some("provider-z"),
        "bind_pty_session 路径必须把 provider_id 写进 launch_history，否则后端 usage 服务读不到 Provider contextWindowTokens"
    );
    assert_eq!(after.model_id.as_deref(), Some("claude-sonnet-4-5"));
}

#[test]
fn list_by_project_normalizes_slashes_and_case() {
    let svc = service();
    add_record(&svc, "p1", "D:\\Work\\Proj");
    add_record(&svc, "p2", "D:/other/proj");

    // 反斜杠库内记录，用正斜杠 + 不同大小写查询也要命中
    let hits = svc.list_by_project("d:/work/proj", 10).expect("list ok");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].project_id, "p1");

    let none = svc.list_by_project("d:/no/match", 10).expect("list ok");
    assert!(none.is_empty());
}

#[test]
fn add_with_pty_session_findable_by_pty_id() {
    let svc = service();
    svc.add_with_pty_session(
        "p1",
        "proj",
        "/tmp/proj",
        "pty-1",
        "codex",
        "wsl",
        Some("Ubuntu"),
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        None, // workspace_snapshot_id
    )
    .expect("add ok");

    let rec = svc
        .find_by_pty_session_id("pty-1")
        .expect("find ok")
        .expect("row exists");
    assert_eq!(rec.project_id, "p1");
    assert_eq!(rec.cli_tool, "codex");
    assert_eq!(rec.wsl_distro.as_deref(), Some("Ubuntu"));

    assert!(svc
        .find_by_pty_session_id("no-such")
        .expect("find ok")
        .is_none());
}

#[test]
fn bind_pty_session_requires_matching_launch_and_cli_tool() {
    let svc = service();
    add_record(&svc, "launch-claude", "/tmp/claude");
    svc.add(
        "launch-codex",
        "codex-project",
        "/tmp/codex",
        "codex",
        "wsl",
        Some("Ubuntu"),
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
    )
    .expect("add codex record");

    assert!(svc
        .bind_pty_session("launch-codex", "pty-codex", "claude", None, None, None)
        .expect("mismatch is not an error")
        .is_none());
    assert!(svc
        .find_by_pty_session_id("pty-codex")
        .expect("find")
        .is_none());

    let id = svc
        .bind_pty_session("launch-codex", "pty-codex", "codex", None, None, None)
        .expect("bind")
        .expect("record id");
    let record = svc
        .find_by_pty_session_id("pty-codex")
        .expect("find")
        .expect("record");
    assert_eq!(record.id, id);
    assert_eq!(record.project_id, "launch-codex");
    assert_eq!(record.cli_tool, "codex");
}

#[test]
fn bind_or_add_created_session_inserts_missing_history_with_model() {
    let svc = service();

    let id = svc
        .bind_or_add_created_session(CreatedLaunchHistory {
            launch_id: "launch-fallback",
            project_name: "proj",
            project_path: "/tmp/proj",
            pty_session_id: "pty-fallback",
            cli_tool: "claude",
            runtime_kind: "local",
            wsl_distro: None,
            workspace_name: None,
            workspace_path: None,
            launch_cwd: Some("/tmp/proj"),
            provider_id: Some("provider-a"),
            provider_account_id: Some("work"),
            model_id: Some("provider-default"),
            provider_selection: Some("inherit"),
            launch_profile_id: None,
            workspace_snapshot_id: None,
        })
        .expect("record created session");

    let record = svc
        .find_by_launch_id("launch-fallback")
        .expect("find history")
        .expect("history row");
    assert_eq!(record.id, id);
    assert_eq!(record.pty_session_id.as_deref(), Some("pty-fallback"));
    assert_eq!(record.model_id.as_deref(), Some("provider-default"));
    assert_eq!(record.provider_account_id.as_deref(), Some("work"));
}

#[test]
fn bind_or_add_created_session_binds_the_resolved_account_to_an_existing_launch() {
    let svc = service();
    add_record(&svc, "launch-bind-account", "/tmp/proj");

    svc.bind_or_add_created_session(CreatedLaunchHistory {
        launch_id: "launch-bind-account",
        project_name: "proj",
        project_path: "/tmp/proj",
        pty_session_id: "pty-bind-account",
        cli_tool: "claude",
        runtime_kind: "local",
        wsl_distro: None,
        workspace_name: None,
        workspace_path: None,
        launch_cwd: Some("/tmp/proj"),
        provider_id: Some("provider-a"),
        provider_account_id: Some("work"),
        model_id: None,
        provider_selection: Some("inherit"),
        launch_profile_id: None,
        workspace_snapshot_id: None,
    })
    .expect("bind created session");

    let record = svc
        .find_by_launch_id("launch-bind-account")
        .expect("find history")
        .expect("history row");
    assert_eq!(record.pty_session_id.as_deref(), Some("pty-bind-account"));
    assert_eq!(record.provider_account_id.as_deref(), Some("work"));
}

#[test]
fn update_session_id_and_resume_source_round_trip() {
    let svc = service();
    let id = add_record(&svc, "p1", "/tmp/proj");

    svc.update_session_id(id, "resume-uuid")
        .expect("set resume");
    svc.update_resume_source(id, "issued").expect("set source");

    let rec = svc
        .find_by_resume_session_id("resume-uuid")
        .expect("find ok")
        .expect("row exists");
    assert_eq!(rec.id, id);
    assert_eq!(rec.resume_source.as_deref(), Some("issued"));

    assert!(svc
        .find_by_resume_session_id("unknown")
        .expect("find ok")
        .is_none());
}

#[test]
fn update_session_started_none_when_launch_id_unknown() {
    let svc = service();
    let result = svc
        .update_session_started("ghost", "pty-x", "resume-x", "claude", "local", None, None)
        .expect("update ok");
    assert!(result.is_none());
}

#[test]
fn update_last_prompt_by_pty_session_id_matches_and_misses() {
    let svc = service();
    svc.add_with_pty_session(
        "p1",
        "proj",
        "/tmp/proj",
        "pty-1",
        "claude",
        "local",
        None,
        None,
        None,
        None,
        None,
        None,
        None, // model_id
        None,
        None,
        None,
    )
    .expect("add ok");

    assert!(svc
        .update_last_prompt_by_pty_session_id("no-such", "hi")
        .expect("ok")
        .is_none());

    let id = svc
        .update_last_prompt_by_pty_session_id("pty-1", "fix the bug")
        .expect("ok")
        .expect("matched");
    assert!(id > 0);

    let rec = svc
        .find_by_pty_session_id("pty-1")
        .expect("find ok")
        .expect("row exists");
    assert_eq!(rec.last_prompt.as_deref(), Some("fix the bug"));
}

#[test]
fn last_prompts_are_read_for_many_sessions_and_only_hold_user_words() {
    let svc = service();
    for (launch, pty) in [("l1", "pty-1"), ("l2", "pty-2"), ("l3", "pty-3")] {
        svc.add_with_pty_session(
            launch,
            "proj",
            "/tmp/proj",
            pty,
            "claude",
            "local",
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
        )
        .expect("add ok");
    }
    let set = |pty: &str, text: &str| svc.update_last_prompt_by_pty_session_id(pty, text);
    assert!(set("pty-1", "修登录").expect("ok").is_some());
    // worker 上报不覆盖用户的话
    assert!(set("pty-1", "[worker-report] id=1 status=completed")
        .expect("ok")
        .is_none());
    set("pty-2", &"长".repeat(300)).expect("ok");

    let ids = ["pty-1", "pty-2", "pty-3", "ghost"].map(str::to_string);
    let prompts = svc.last_prompts_by_pty_session_ids(&ids).expect("read ok");
    assert_eq!(prompts.len(), 2);
    assert_eq!(prompts["pty-1"], "修登录");
    assert_eq!(prompts["pty-2"].chars().count(), 200);
    assert!(svc
        .last_prompts_by_pty_session_ids(&[])
        .expect("read ok")
        .is_empty());
}

/// 旧版本已经存进去的代发消息，读的时候也不给。
#[test]
fn stored_app_messages_are_not_reported_as_the_last_prompt() {
    let svc = service();
    let id = add_record(&svc, "p1", "/tmp/proj");
    svc.bind_pty_session("p1", "pty-1", "claude", None, None, None)
        .expect("bind ok");
    svc.update_last_prompt(id, "[worker-report] id=1")
        .expect("update ok");
    let prompts = svc
        .last_prompts_by_pty_session_ids(&["pty-1".to_string()])
        .expect("read ok");
    assert!(prompts.is_empty());
}

#[test]
fn update_last_prompt_by_id() {
    let svc = service();
    let id = add_record(&svc, "p1", "/tmp/proj");
    svc.update_last_prompt(id, "prompt text")
        .expect("update ok");

    let rec = &svc.list(1).expect("list ok")[0];
    assert_eq!(rec.last_prompt.as_deref(), Some("prompt text"));
}

#[test]
fn touch_by_session_id_updates_timestamp_or_returns_none() {
    let svc = service();
    let id = add_record(&svc, "p1", "/tmp/proj");
    svc.update_session_id(id, "resume-1").expect("set resume");

    assert!(svc.touch_by_session_id("unknown").expect("ok").is_none());
    assert_eq!(svc.touch_by_session_id("resume-1").expect("ok"), Some(id));
}

#[test]
fn delete_and_clear_remove_records() {
    let svc = service();
    let id1 = add_record(&svc, "p1", "/tmp/a");
    add_record(&svc, "p2", "/tmp/b");

    svc.delete(id1).expect("delete ok");
    let remaining = svc.list(10).expect("list ok");
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].project_id, "p2");

    svc.clear().expect("clear ok");
    assert!(svc.list(10).expect("list ok").is_empty());
}
