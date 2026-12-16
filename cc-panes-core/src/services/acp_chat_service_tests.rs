#[test]
fn session_resume_capability_is_an_object_not_a_bool() {
    // DeepSeek Harness 实测的 initialize：没有 loadSession，只有 sessionCapabilities.resume = {}。
    let dsh = serde_json::json!({
        "mcpCapabilities": {"http": true},
        "sessionCapabilities": {"close": {}, "list": {}, "resume": {}},
    });
    assert!(super::supports_session_resume(Some(&dsh)));
    assert!(!super::supports_session_resume(Some(
        &serde_json::json!({"sessionCapabilities": {"resume": null}})
    )));
    assert!(!super::supports_session_resume(Some(
        &serde_json::json!({"loadSession": true})
    )));
    assert!(!super::supports_session_resume(None));
}

#[test]
fn config_options_accept_id_as_config_id() {
    let options = super::normalize_config_options(serde_json::json!([
        {"id": "model", "category": "model", "currentValue": "opus"},
        {"configId": "effort", "id": "ignored", "currentValue": "high"},
        {"configId": "", "id": "mode"},
        {"name": "no id"}
    ]));
    assert_eq!(options[0]["configId"], "model");
    assert_eq!(options[0]["id"], "model", "original id is kept");
    assert_eq!(options[1]["configId"], "effort");
    assert_eq!(options[2]["configId"], "mode");
    assert!(options[3].get("configId").is_none());
    assert_eq!(super::config_option_id(&options[1]), Some("effort"));
    assert_eq!(
        super::config_option_id(&serde_json::json!({"id": "x"})),
        Some("x")
    );
}

use super::*;

fn kinds(list: &[&str]) -> Vec<String> {
    list.iter().map(|kind| kind.to_string()).collect()
}

#[test]
fn auto_approve_empty_policy_always_asks() {
    assert!(!auto_approves(&[], Some("read")));
    assert!(!auto_approves(&[], None));
}

#[test]
fn http_mcp_falls_back_to_stdio_proxy_when_ctl_resolvable() {
    let server = json!({"type": "http", "name": "ccpanes", "url": "http://127.0.0.1:1/mcp"});
    let fallback = http_to_stdio_fallback(&server, Some("C:/ctl.exe"))
        .expect("ctl resolvable must produce a stdio entry");
    assert_eq!(fallback["name"], json!("ccpanes"));
    assert_eq!(fallback["command"], json!("C:/ctl.exe"));
    assert_eq!(fallback["args"], json!(["mcp-proxy"]));
    assert!(
        fallback.get("type").is_none(),
        "stdio entry must not carry type=http: {fallback}"
    );
}

#[test]
fn http_mcp_is_dropped_when_ctl_missing() {
    let server = json!({"type": "http", "name": "ccpanes"});
    assert!(http_to_stdio_fallback(&server, None).is_none());
}

#[test]
fn auto_approve_wildcard_covers_everything() {
    let policy = kinds(&["*"]);
    assert!(auto_approves(&policy, Some("execute")));
    assert!(auto_approves(&policy, None));
}

#[test]
fn auto_approve_matches_listed_kinds_only() {
    let policy = kinds(&["read", "search"]);
    assert!(auto_approves(&policy, Some("read")));
    assert!(auto_approves(&policy, Some("search")));
    assert!(!auto_approves(&policy, Some("edit")));
    assert!(!auto_approves(&policy, Some("execute")));
}

#[test]
fn auto_approve_missing_kind_is_other() {
    assert!(!auto_approves(&kinds(&["read"]), None));
    assert!(auto_approves(&kinds(&["other"]), None));
    assert!(auto_approves(&kinds(&["other"]), Some("")));
}

/// Kimi CLI 实测：权限请求与 tool_call 均不带 kind，标题为 `工具名: 参数`。
#[test]
fn infer_kind_from_kimi_style_titles() {
    assert_eq!(
        infer_tool_kind_from_title("Shell: echo acp-probe-ok"),
        Some("execute")
    );
    assert_eq!(
        infer_tool_kind_from_title("WriteFile: probe.txt"),
        Some("edit")
    );
    assert_eq!(
        infer_tool_kind_from_title("StrReplaceFile: existing.txt"),
        Some("edit")
    );
    assert_eq!(
        infer_tool_kind_from_title("ReadFile: existing.txt"),
        Some("read")
    );
    assert_eq!(infer_tool_kind_from_title("Grep: hello"), Some("search"));
    assert_eq!(
        infer_tool_kind_from_title("FetchURL: https://x"),
        Some("fetch")
    );
    assert_eq!(infer_tool_kind_from_title("TaskStop: 3"), None);
    assert_eq!(
        infer_tool_kind_from_title("Print the required shell marker"),
        None
    );
    assert_eq!(infer_tool_kind_from_title(""), None);
}

fn options(kinds: &[&str]) -> Vec<Value> {
    kinds
        .iter()
        .enumerate()
        .map(|(index, kind)| json!({"optionId": format!("o{index}"), "kind": kind}))
        .collect()
}

/// Claude / Kimi / OpenCode / Copilot 实测的标准三选项：恰好一个 allow_once。
#[test]
fn pick_option_standard_approval_selects_allow_once() {
    let claude = options(&["reject_once", "allow_once", "allow_always"]);
    assert_eq!(pick_auto_approve_option(&claude, false), Some(json!("o1")));
    let copilot = options(&["allow_once", "allow_always", "reject_once"]);
    assert_eq!(pick_auto_approve_option(&copilot, false), Some(json!("o0")));
}

/// Cursor AskQuestion / Codex 沙箱权限档：多个 allow_once 并列 = 提问，不代答。
#[test]
fn pick_option_refuses_multi_choice_questions_per_kind() {
    let question = options(&["allow_once", "allow_once", "allow_once", "reject_once"]);
    assert_eq!(pick_auto_approve_option(&question, false), None);
    let codex_profile = options(&["allow_once", "allow_once", "allow_always", "reject_once"]);
    assert_eq!(pick_auto_approve_option(&codex_profile, false), None);
}

/// 通配（Automations）必须推进：多选也取第一个 allow，全拒绝集取第一个。
#[test]
fn pick_option_wildcard_always_progresses() {
    let question = options(&["allow_once", "allow_once", "reject_once"]);
    assert_eq!(pick_auto_approve_option(&question, true), Some(json!("o0")));
    let rejects = options(&["reject_once", "reject_always"]);
    assert_eq!(pick_auto_approve_option(&rejects, true), Some(json!("o0")));
    assert_eq!(pick_auto_approve_option(&rejects, false), None);
    assert_eq!(pick_auto_approve_option(&[], true), None);
}

#[test]
fn agent_title_overrides_auto_but_not_user() {
    assert!(agent_title_should_apply(&json!({"title": ""})));
    assert!(agent_title_should_apply(&json!({"title": "first prompt…"})));
    assert!(agent_title_should_apply(&json!({"titleSource": "auto"})));
    assert!(agent_title_should_apply(&json!({"titleSource": "agent"})));
    assert!(!agent_title_should_apply(&json!({"titleSource": "user"})));
}

#[test]
fn apply_agent_title_writes_meta_and_respects_user_rename() {
    let dir = std::env::temp_dir().join(format!(
        "acp-meta-test-{}-{}",
        std::process::id(),
        unix_millis()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("sess-1.json");
    std::fs::write(
        &path,
        json!({"title": "帮我看看这个仓库…", "createdAt": 1}).to_string(),
    )
    .unwrap();

    apply_agent_title(&dir, "sess-1", "  Repo walkthrough\n and data flow  ");
    let meta = read_meta(&path).unwrap();
    assert_eq!(meta["title"], json!("Repo walkthrough and data flow"));
    assert_eq!(meta["titleSource"], json!("agent"));

    // 用户手改后 agent 再发标题不得覆盖。
    std::fs::write(
        &path,
        json!({"title": "我的命名", "titleSource": "user"}).to_string(),
    )
    .unwrap();
    apply_agent_title(&dir, "sess-1", "Agent title");
    assert_eq!(read_meta(&path).unwrap()["title"], json!("我的命名"));

    // 非法 id / 空标题 / 不存在的 meta 都静默不写。
    apply_agent_title(&dir, "../evil", "x");
    apply_agent_title(&dir, "sess-1", "   ");
    apply_agent_title(&dir, "missing", "x");
    assert!(!dir.join("missing.json").exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn resume_preserves_user_title_ownership_and_other_metadata() {
    let dir = tempfile::tempdir().unwrap();
    let service = AcpChatService::new(dir.path().into());
    service.write_chat_meta("session-1", "fake", "/original", None);
    service
        .rename_chat_history("session-1", "My title")
        .unwrap();
    let path = dir.path().join("session-1.json");
    let mut meta = read_meta(&path).unwrap();
    meta["futureMetadata"] = json!({"pinned": true});
    let created = meta["createdAt"].clone();
    std::fs::write(&path, meta.to_string()).unwrap();

    // A fresh runtime service sees the same persisted conversation on resume.
    let resumed = AcpChatService::new(dir.path().into());
    resumed.write_chat_meta("session-1", "fake", "/resumed", None);
    apply_agent_title(dir.path(), "session-1", "Agent replacement");
    let meta = read_meta(&path).unwrap();
    assert_eq!(meta["title"], "My title");
    assert_eq!(meta["titleSource"], "user");
    assert_eq!(meta["createdAt"], created);
    assert_eq!(meta["futureMetadata"], json!({"pinned": true}));
    assert_eq!(meta["cwd"], "/resumed");
}

#[test]
fn resume_still_accepts_agent_titles_after_user_clears_their_title() {
    let dir = tempfile::tempdir().unwrap();
    let service = AcpChatService::new(dir.path().into());
    service.write_chat_meta("session-2", "fake", "/repo", None);
    service
        .rename_chat_history("session-2", "User title")
        .unwrap();
    service.rename_chat_history("session-2", "").unwrap();
    service.write_chat_meta("session-2", "fake", "/repo", None);
    apply_agent_title(dir.path(), "session-2", "New agent title");
    let meta = read_meta(&dir.path().join("session-2.json")).unwrap();
    assert_eq!(meta["title"], "New agent title");
    assert_eq!(meta["titleSource"], "agent");
}

#[test]
fn pick_option_single_allow_always_is_accepted() {
    let only_always = options(&["allow_always", "reject_once"]);
    assert_eq!(
        pick_auto_approve_option(&only_always, false),
        Some(json!("o0"))
    );
}

#[test]
fn permission_request_keys_distinguish_id_types() {
    assert_eq!(permission_request_key(&json!(7)), "n7");
    assert_eq!(permission_request_key(&json!("7")), "s7");
    assert_ne!(
        permission_request_key(&json!(7)),
        permission_request_key(&json!("7"))
    );
}

#[test]
fn trim_record_ending_strips_crlf() {
    assert_eq!(trim_record_ending(b"{}\r\n"), b"{}");
    assert_eq!(trim_record_ending(b"{}\n"), b"{}");
    assert_eq!(trim_record_ending(b"{}"), b"{}");
}
