use super::*;
use serde_json::json;

#[test]
fn stop_with_error_reason_reports_error() {
    let error = json!({"hookEventName": "Stop", "terminationReason": "ERROR", "error": "boom"});
    assert_eq!(reported_event("turn-end", &error), "error");

    for reason in ["NO_TOOL_CALL", "USER_CANCELED", "MAX_INVOCATIONS"] {
        let payload = json!({"terminationReason": reason});
        assert_eq!(reported_event("turn-end", &payload), "turn-end");
    }
    assert_eq!(reported_event("turn-end", &Value::Null), "turn-end");
    // 只有 Stop 会改名
    assert_eq!(
        reported_event("tool-after", &json!({"terminationReason": "ERROR"})),
        "tool-after"
    );
}

/// agy 1.5.22 实测的 SessionStart 输入（字段名 camelCase）。
#[test]
fn conversation_id_comes_from_camel_case_session_start_payload() {
    let payload = json!({
        "conversationId": "c9b712f8-a789-4c25-8062-897aa09eedc4",
        "cwd": "/tmp/proj",
        "hookEventName": "SessionStart",
        "modelName": "gemini-4-carbon-medium",
        "rootConversationId": "c9b712f8-a789-4c25-8062-897aa09eedc4",
        "workspacePaths": ["/tmp/proj", "/tmp/staging"]
    });
    assert_eq!(
        conversation_id(&payload),
        Some("c9b712f8-a789-4c25-8062-897aa09eedc4")
    );
    assert_eq!(
        conversation_id(&json!({"session_id": "claude-style"})),
        None
    );
    assert_eq!(conversation_id(&json!({"conversationId": "  "})), None);
}

fn env_of(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
    let map: std::collections::HashMap<String, String> = pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    move |key| map.get(key).cloned()
}

#[test]
fn launch_cwd_skips_the_per_session_staging_dir() {
    let env = env_of(&[
        ("CC_PANES_DATA_DIR", "/data"),
        ("CC_PANES_PTY_SESSION_ID", "s1"),
        ("CC_PANES_PROJECT_PATH", "/work/proj"),
    ]);
    let trusted = json!({
        "cwd": "/work/proj",
        "workspacePaths": ["/work/proj", "/data/skill-staging/s1"]
    });
    assert_eq!(resume_cwd(&trusted, &env).as_deref(), Some("/work/proj"));

    let workspace = json!({
        "cwd": "/data/skill-staging/s1",
        "workspacePaths": ["/data/skill-staging/s1", "/work/ws"]
    });
    assert_eq!(resume_cwd(&workspace, &env).as_deref(), Some("/work/ws"));
}

/// 审阅 #7：只按「数据目录 + 本会话 id」认 staging；用户自己叫 skill-staging 的目录照常用。
#[test]
fn staging_is_identified_by_full_root_and_session_id() {
    let env = env_of(&[
        ("CC_PANES_DATA_DIR", "/data"),
        ("CC_PANES_PTY_SESSION_ID", "s1"),
    ]);
    let users_dir = json!({ "cwd": "/home/me/skill-staging/notes" });
    assert_eq!(
        resume_cwd(&users_dir, &env).as_deref(),
        Some("/home/me/skill-staging/notes")
    );
    // 别的会话的 staging 也不是本会话的，但它不可能出现在本会话的输入里；这里只验证
    // 判定只认本会话
    let other_session = json!({ "cwd": "/data/skill-staging/s2" });
    assert_eq!(
        resume_cwd(&other_session, &env).as_deref(),
        Some("/data/skill-staging/s2")
    );
    let nested = json!({ "cwd": "/data/skill-staging/s1/.agents" });
    assert_eq!(resume_cwd(&nested, &env), None);
}

/// 输入里只有 staging（启动目录未被信任）：显式启动目录 → 工作空间 → 项目。
#[test]
fn staging_only_payload_falls_back_to_launch_cwd_then_workspace_then_project() {
    let untrusted = json!({
        "cwd": "/data/skill-staging/s1",
        "workspacePaths": ["/data/skill-staging/s1"]
    });
    let base = [
        ("CC_PANES_DATA_DIR", "/data"),
        ("CC_PANES_PTY_SESSION_ID", "s1"),
        ("CC_PANES_PROJECT_PATH", "/work/ws/app"),
    ];
    let mut all = base.to_vec();
    all.push(("CC_PANES_WORKSPACE_PATH", "/work/ws"));
    all.push((LAUNCH_CWD_ENV, "/work/ws/app/sub"));
    assert_eq!(
        resume_cwd(&untrusted, &env_of(&all)).as_deref(),
        Some("/work/ws/app/sub")
    );
    all.pop();
    assert_eq!(
        resume_cwd(&untrusted, &env_of(&all)).as_deref(),
        Some("/work/ws")
    );
    assert_eq!(
        resume_cwd(&untrusted, &env_of(&base)).as_deref(),
        Some("/work/ws/app")
    );
}

#[test]
fn every_event_answers_with_an_empty_json_object() {
    for event in ["session-init", "prompt-before", "tool-after", "turn-end"] {
        let out: Value = serde_json::from_str(response_for(event)).unwrap();
        assert_eq!(out, json!({}), "{event}");
    }
}
