use super::*;

#[test]
fn endpoint_base_strips_the_launch_token() {
    assert_eq!(
        endpoint_base("http://127.0.0.1:53943/?token=x2Q7Ba0w"),
        "http://127.0.0.1:53943"
    );
    assert_eq!(
        endpoint_base("http://127.0.0.1:8080"),
        "http://127.0.0.1:8080"
    );
}

#[test]
fn set_cookie_headers_become_one_cookie_header() {
    let cookie = cookie_header(
        [
            "dsh-auth-abc=v1; Max-Age=2592000; Path=/; HttpOnly; SameSite=Strict",
            "other=v2; Path=/",
        ]
        .into_iter(),
    );
    assert_eq!(cookie.as_deref(), Some("dsh-auth-abc=v1; other=v2"));
    assert_eq!(cookie_header(std::iter::empty()), None);
}

fn session(id: &str, running: bool, updated_at: Option<&str>) -> DshSessionInfo {
    DshSessionInfo {
        session_id: id.to_string(),
        running,
        updated_at: updated_at.map(str::to_string),
    }
}

/// leader 识别的三分支：0 个 running → None（调用不是从 dsh 会话发起）；
/// 恰好 1 个 → 锁定；多个 → 取 updatedAt 最新（agent 正在跑轮次的那个
/// 大概率刚更新过）。
#[test]
fn pick_running_session_covers_zero_one_many() {
    assert!(pick_running_session(&[session("a", false, None)]).is_none());
    assert!(pick_running_session(&[]).is_none());

    let sessions = [session("a", false, None), session("b", true, None)];
    assert_eq!(pick_running_session(&sessions).unwrap().session_id, "b");

    let sessions = [
        session("old", true, Some("2026-08-14T10:00:00Z")),
        session("new", true, Some("2026-08-14T12:00:00Z")),
        session("idle", false, Some("2026-08-14T13:00:00Z")),
    ];
    assert_eq!(pick_running_session(&sessions).unwrap().session_id, "new");
}

/// updatedAt 缺失的 running 会话排最前（最不可能是调用者）——
/// 有时间戳的候选必须赢过没有的。
#[test]
fn pick_running_session_prefers_timestamped_candidates() {
    let sessions = [
        session("no-ts", true, None),
        session("with-ts", true, Some("2026-08-14T12:00:00Z")),
    ];
    assert_eq!(
        pick_running_session(&sessions).unwrap().session_id,
        "with-ts"
    );
}

/// session.list 的真实响应形状必须能反序列化（字段是 camelCase，
/// 且有一堆我们不关心的字段要被忽略）。
#[test]
fn dsh_session_info_deserializes_the_real_shape() {
    let raw = serde_json::json!([{
        "sessionId": "session-abc",
        "updatedAt": "2026-08-14T09:21:44.048Z",
        "running": true,
        "blank": false,
        "cwd": "/some/where",
        "agentPreset": "default"
    }]);
    let parsed: Vec<DshSessionInfo> = serde_json::from_value(raw).unwrap();
    assert_eq!(parsed[0].session_id, "session-abc");
    assert!(parsed[0].running);
}

/// 0.2.x 的 `session/list` 把 updatedAt 改成了毫秒数（字符串形态会让整份清单
/// 反序列化失败，leader 识别随之静默失效）。
#[test]
fn dsh_session_info_accepts_millisecond_timestamps() {
    let raw = serde_json::json!([
        { "sessionId": "older", "updatedAt": 1_764_800_000_000_u64, "running": true },
        { "sessionId": "newer", "updatedAt": 1_764_900_000_000_u64, "running": true },
        { "sessionId": "none", "running": true }
    ]);
    let parsed: Vec<DshSessionInfo> = serde_json::from_value(raw).unwrap();
    assert_eq!(pick_running_session(&parsed).unwrap().session_id, "newer");
}

#[test]
fn envelope_wraps_the_request_in_the_gateway_args_shape() {
    let body = envelope("workspace/create", "request", json!({ "path": "/p" }));
    assert_eq!(body["method"], "workspace/create");
    assert_eq!(body["payload"]["args"]["request"]["path"], "/p");
    assert_eq!(body["payload"].as_object().unwrap().len(), 1);
}

/// 本机联调：真实 dsh web 实例 + token 交换 + RPC。
/// `DSH_LIVE_DATA=<dir> cargo test -p cc-panes --lib live_web_rpc -- --ignored --nocapture`
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "needs a real dsh install"]
async fn live_web_rpc() {
    use cc_panes_core::models::dsh::DshLaunchSpec;
    use cc_panes_core::services::DshService;
    use cc_panes_core::utils::AppPaths;
    let data = std::env::var("DSH_LIVE_DATA").expect("DSH_LIVE_DATA");
    let project = std::path::PathBuf::from(&data).join("project");
    std::fs::create_dir_all(&project).unwrap();
    let service = std::sync::Arc::new(DshService::new(&AppPaths::new(Some(data.clone()))));
    let spec = DshLaunchSpec {
        project_dir: Some(project.to_string_lossy().into_owned()),
        workspace_path: Some(project.to_string_lossy().into_owned()),
        ..Default::default()
    };
    let instance = tokio::task::block_in_place(|| service.start("rpc-tab", &spec)).unwrap();
    assert!(
        instance.url.contains("token="),
        "{}",
        endpoint_base(&instance.url)
    );

    let client = loopback_client().unwrap();
    let bare = client
        .post(format!("{}/api/session/list", endpoint_base(&instance.url)))
        .json(&envelope("session/list", "_request", json!({})))
        .send()
        .await
        .unwrap();
    println!("without cookie: HTTP {}", bare.status());

    let endpoint = connect(&client, &instance.url).await.unwrap();
    let created = call_dsh(
        &client,
        &endpoint,
        "workspace/create",
        "request",
        json!({ "path": project.to_string_lossy() }),
    )
    .await;
    println!("workspace/create: {created:?}");
    let session = call_dsh(
        &client,
        &endpoint,
        "session/create",
        "request",
        json!({ "cwd": project.to_string_lossy() }),
    )
    .await;
    println!("session/create: {session:?}");
    let session_id = session
        .as_ref()
        .ok()
        .and_then(|v| {
            v.pointer("/sessionId")
                .or_else(|| v.pointer("/session/sessionId"))
        })
        .and_then(|v| v.as_str())
        .map(str::to_string);
    if let Some(id) = &session_id {
        println!(
            "session/prompt: {:?}",
            prompt_session(&instance.url, id, "reply with the word ok").await
        );
    }
    let sessions = list_sessions(&instance.url).await;
    println!("session/list: {sessions:?}");
    assert!(created.is_ok() && sessions.is_ok());

    // 分组推送：`project` 已以默认标题注册过，应被改名为「工作空间 · 项目」；
    // 新目录直接拿到分组标题。再 create 一次（幂等）读回标题核对。
    let second = std::path::PathBuf::from(&data).join("second");
    std::fs::create_dir_all(&second).unwrap();
    let entries = vec![
        DshWorkspaceEntry {
            path: project.to_string_lossy().into_owned(),
            title: "演示 · project".into(),
        },
        DshWorkspaceEntry {
            path: second.to_string_lossy().into_owned(),
            title: "演示 · 第二个".into(),
        },
    ];
    push_workspaces(instance.url.clone(), entries.clone()).await;
    for entry in &entries {
        let value = call_dsh(
            &client,
            &endpoint,
            "workspace/create",
            "request",
            json!({ "path": entry.path }),
        )
        .await
        .unwrap();
        println!("after push: {value}");
        assert_eq!(value["workspace"]["title"], entry.title.as_str());
    }
    tokio::task::block_in_place(|| service.stop("rpc-tab")).unwrap();
}

fn entry(path: &str, title: &str) -> DshWorkspaceEntry {
    DshWorkspaceEntry {
        path: path.to_string(),
        title: title.to_string(),
    }
}

/// dsh 的默认标题（目录名）与我们自己写过的过时标题可以改；
/// 用户在 dsh 里手动起的名字不能改。
#[test]
fn only_default_or_previously_generated_titles_are_rewritten() {
    let target = entry("/code/repo", "宝管家 · repo");
    assert!(title_is_managed("repo", "/code/repo", &target));
    // dsh 存的是 realpath，最后一段可能与我们登记的不同。
    assert!(title_is_managed("real-repo", "/private/real-repo", &target));
    // 工作空间改名 / 项目改别名后的旧标题。
    assert!(title_is_managed("旧名 · repo", "/code/repo", &target));
    assert!(title_is_managed("宝管家 · 旧别名", "/code/repo", &target));
    // 用户自己的命名。
    assert!(!title_is_managed("我的主仓库", "/code/repo", &target));
    assert!(!title_is_managed("别的 · 东西", "/code/repo", &target));
    // 工作空间根目录条目没有分隔符，只认默认标题。
    let root = entry("/code/ws", "宝管家");
    assert!(title_is_managed("ws", "/code/ws", &root));
    assert!(!title_is_managed("随便", "/code/ws", &root));
}

/// `workspace/create` 的真实返回形状（WorkspaceCreateValue）。
#[test]
fn create_reply_deserializes() {
    let raw = serde_json::json!({
        "workspace": {
            "workspaceId": "ws-1",
            "path": "/code/repo",
            "title": "repo",
            "sessionIds": [],
            "createdAt": "2026-12-04T00:00:00Z",
            "updatedAt": "2026-12-04T00:00:00Z"
        },
        "created": true
    });
    let parsed: DshCreateValue = serde_json::from_value(raw).unwrap();
    assert!(parsed.created);
    assert_eq!(parsed.workspace.workspace_id, "ws-1");
    assert_eq!(parsed.workspace.title, "repo");
}
