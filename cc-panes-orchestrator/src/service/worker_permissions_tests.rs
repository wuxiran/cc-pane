use super::*;

#[tokio::test]
async fn leader_verdict_reaches_the_waiting_hook() {
    let id = hold("leader-1");
    assert!(answer(&id, "someone-else", PermissionVerdict::Allow).is_err());
    let waiter = tokio::spawn({
        let id = id.clone();
        async move { wait(&id, std::time::Duration::from_secs(5)).await }
    });
    tokio::task::yield_now().await;
    answer(&id, "leader-1", PermissionVerdict::Deny("先跑测试".into())).unwrap();
    assert_eq!(
        waiter.await.unwrap(),
        Some(PermissionVerdict::Deny("先跑测试".into()))
    );
    assert!(answer(&id, "leader-1", PermissionVerdict::Allow).is_err());
}

#[tokio::test]
async fn unanswered_request_times_out_to_the_user() {
    let id = hold("leader-1");
    assert_eq!(wait(&id, std::time::Duration::from_millis(20)).await, None);
    assert!(answer(&id, "leader-1", PermissionVerdict::Allow).is_err());
}

#[test]
fn hook_output_and_notice_shapes() {
    let deny = verdict_hook_output(&PermissionVerdict::Deny("别删".into()));
    assert_eq!(deny["hookSpecificOutput"]["decision"]["behavior"], "deny");
    assert_eq!(
        deny["hookSpecificOutput"]["decision"]["message"],
        "leader 拒绝：别删"
    );
    let worker: TaskBinding = serde_json::from_value(serde_json::json!({
        "id": "w1", "title": "fix", "role": "worker", "projectPath": "/r", "cliTool": "claude",
        "status": "running", "progress": 0, "sortOrder": 0, "createdAt": "n", "updatedAt": "n"
    }))
    .unwrap();
    let notice = leader_notice_text(
        "r1",
        &worker,
        "Bash",
        &serde_json::json!({"command": "rm -rf target"}),
    );
    assert!(notice.starts_with("[worker-permission] request=r1 worker=w1"));
    assert!(notice.contains("想执行 Bash：rm -rf target"));
    assert!(notice.contains("answer_worker_permission(requestId=\"r1\""));
}
