//! 1.13 前置：TaskBinding / 协作 / plan 工具入口的特征测试（经真实 `McpToolHandler` 方法，
//! 基于 `AppState::for_test`）。覆盖 TaskBinding 更新与 report revision（终态新版本只自动
//! 汇报一次）、report_to_leader / ask_leader / answer_worker_permission / retry_task /
//! send_to_worker 的入口校验与错误文本，以及「自动汇报 → 下发指令 → 提问」在各会话上的先后。
use super::test_support::*;
use super::*;
use std::time::Duration;

const LEADER_SESSION: &str = "leader-session";
const WORKER_SESSION: &str = "worker-1";

struct Collab {
    app: TestApp,
    backend: Arc<DirectiveTestBackend>,
    leader: TaskBinding,
    worker: TaskBinding,
}

impl Collab {
    fn handler(&self) -> McpToolHandler {
        McpToolHandler::new(self.app.state.clone())
    }
}

/// leader + 一个 worker，会话都空闲（后端与状态机都是 Idle）；两边的 launchId 都登记在 launch_history 里，
/// 所以 `caller("leader-launch")` / `caller("worker-launch")` 能解析出调用方会话。
fn collab() -> Collab {
    let backend = Arc::new(DirectiveTestBackend::default());
    let app = AppState::for_test(backend.clone());
    let (leader, workers) =
        register_directive_plan(&app.state.task_binding_service, &[WORKER_SESSION]);
    for session in [LEADER_SESSION, WORKER_SESSION] {
        backend.set_status(session, SessionStatus::Idle);
        app.state.session_state_machine.on_event(
            session,
            &cc_cli_adapters::CcPaneEvent::TurnEnd,
            None,
            &serde_json::json!({}),
        );
    }
    for (launch_id, session) in [
        ("leader-launch", LEADER_SESSION),
        ("worker-launch", WORKER_SESSION),
    ] {
        app.state
            .launch_history_service
            .add_with_pty_session(
                launch_id, "repo", "D:/repo", session, "claude", "local", None, None, None, None,
                None, None, None, None, None, None,
            )
            .unwrap();
    }
    Collab {
        app,
        backend,
        leader,
        worker: workers.into_iter().next().unwrap(),
    }
}

/// 带 `?launchId=` 的 MCP 调用上下文（与 cli-adapters 写进 MCP URL 的形状一致）。
fn caller(launch_id: &str) -> Extensions {
    let (parts, _) = http::Request::builder()
        .uri(format!("/mcp?launchId={launch_id}"))
        .body(())
        .unwrap()
        .into_parts();
    let mut extensions = Extensions::default();
    extensions.insert(parts);
    extensions
}

fn json(text: &str) -> serde_json::Value {
    serde_json::from_str(text).unwrap_or_else(|_| panic!("不是 JSON：{text}"))
}

fn params<T: serde::de::DeserializeOwned>(value: serde_json::Value) -> Parameters<T> {
    Parameters(serde_json::from_value(value).expect("params"))
}

fn submits_to(backend: &DirectiveTestBackend, session: &str) -> Vec<String> {
    backend
        .submits()
        .into_iter()
        .filter(|(sid, _)| sid == session)
        .map(|(_, text)| text)
        .collect()
}

/// 等后台任务（自动汇报是 `tokio::spawn` 出去的）把提交写够 `count` 条。
async fn wait_for_submits(backend: &DirectiveTestBackend, count: usize) {
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while backend.submits().len() < count {
        assert!(
            std::time::Instant::now() < deadline,
            "等不到第 {count} 次提交：{:?}",
            backend.submits()
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// 让已派出的后台任务跑完一轮，用来断言「没有再提交」。
async fn settle() {
    tokio::time::sleep(Duration::from_millis(100)).await;
}

/// update_task_binding 走 `update_binding_and_notify`：非终态更新不汇报；进入终态产生新的
/// report revision，自动向 leader 汇报一次；之后只改 metadata（revision 不变）不再汇报。
/// 非法的 status / role 字符串被忽略，不报错。
#[tokio::test]
async fn update_task_binding_reports_each_terminal_revision_once() {
    let c = collab();
    let handler = c.handler();
    let id = c.worker.id.clone();

    let progress = json(
        &handler
            .update_task_binding(params(serde_json::json!({ "id": id, "progress": 40 })))
            .await,
    );
    assert_eq!(progress["progress"], 40);
    let revision_before = progress["reportRevision"].clone();
    settle().await;
    assert!(c.backend.submits().is_empty(), "非终态不汇报");

    let done = json(
        &handler
            .update_task_binding(params(serde_json::json!({
                "id": id, "status": "completed", "completionSummary": "all green",
            })))
            .await,
    );
    assert_eq!(done["status"], "completed");
    assert_ne!(
        done["reportRevision"], revision_before,
        "终态产生新的 revision"
    );
    wait_for_submits(&c.backend, 1).await;
    let reports = submits_to(&c.backend, LEADER_SESSION);
    assert_eq!(reports.len(), 1);
    assert!(reports[0].contains("all green"), "{}", reports[0]);

    let touched = json(
        &handler
            .update_task_binding(params(serde_json::json!({
                "id": id, "metadata": { "note": 1 }, "status": "bogus", "role": "bogus",
            })))
            .await,
    );
    assert_eq!(touched["status"], "completed", "非法 status 被忽略");
    assert_eq!(touched["reportRevision"], done["reportRevision"]);
    settle().await;
    assert_eq!(c.backend.submits().len(), 1, "revision 没变就不再汇报");

    let missing = handler
        .update_task_binding(params(serde_json::json!({ "id": "ghost", "progress": 1 })))
        .await;
    assert!(
        missing.starts_with("错误: 更新 TaskBinding 失败: "),
        "{missing}"
    );
}

/// report_to_leader：找不到 worker 时跳过（JSON 形状固定）；正常时立刻投给空闲的 leader。
#[tokio::test]
async fn report_to_leader_returns_leader_report_result() {
    let c = collab();
    let handler = c.handler();
    let missing = json(
        &handler
            .report_to_leader(params(serde_json::json!({ "workerId": "ghost" })))
            .await,
    );
    assert_eq!(
        missing,
        serde_json::json!({ "sent": false, "skipReason": "worker not found" })
    );

    let sent = json(
        &handler
            .report_to_leader(params(serde_json::json!({
                "workerId": c.worker.id, "status": "running", "summary": "halfway",
            })))
            .await,
    );
    assert_eq!(
        sent,
        serde_json::json!({ "sent": true, "skipReason": null })
    );
    let reports = submits_to(&c.backend, LEADER_SESSION);
    assert_eq!(reports.len(), 1);
    assert!(reports[0].contains("halfway"), "{}", reports[0]);

    let bad = json(
        &handler
            .report_to_leader(params(serde_json::json!({
                "workerId": c.worker.id, "status": "bogus",
            })))
            .await,
    );
    assert_eq!(bad["sent"], false);
    assert!(
        bad["skipReason"]
            .as_str()
            .unwrap()
            .starts_with("invalid status: "),
        "{bad}"
    );
}

/// ask_leader：空问题、没有调用方身份、调用方没有 leader 各有固定错误；正常时问题经
/// leader 的终端队列送达，回复里带「结束本轮等待」的提示。
#[tokio::test]
async fn ask_leader_validates_caller_and_delivers_question() {
    let c = collab();
    let handler = c.handler();
    let ask = |question: &str, worker_id: Option<&str>| {
        let mut value = serde_json::json!({ "question": question, "options": ["a", "b"] });
        if let Some(id) = worker_id {
            value["workerId"] = serde_json::json!(id);
        }
        params::<McpAskLeaderParams>(value)
    };

    let empty = json(
        &handler
            .ask_leader(ask("  ", None), caller("worker-launch"))
            .await,
    );
    assert_eq!(empty, serde_json::json!({ "error": "question 不能为空" }));

    let anonymous = json(
        &handler
            .ask_leader(ask("q?", None), Extensions::default())
            .await,
    );
    assert_eq!(
        anonymous["error"],
        "拒绝 send_to_worker：调用方缺少 launchId 身份上下文"
    );

    let leader_asks = json(
        &handler
            .ask_leader(ask("q?", None), caller("leader-launch"))
            .await,
    );
    assert_eq!(
        leader_asks["error"],
        "你没有 leader（不是被派出的 worker），直接问用户即可"
    );

    let sent = json(
        &handler
            .ask_leader(ask("which db?", None), caller("worker-launch"))
            .await,
    );
    assert_eq!(sent["sent"], true, "{sent}");
    assert!(sent["next"].as_str().unwrap().starts_with("结束本轮等待"));
    let questions = submits_to(&c.backend, LEADER_SESSION);
    assert_eq!(questions.len(), 1);
    assert!(questions[0].contains("which db?"), "{}", questions[0]);

    // 显式 workerId 优先于调用方身份。
    let explicit = json(
        &handler
            .ask_leader(ask("again?", Some(&c.worker.id)), Extensions::default())
            .await,
    );
    assert_eq!(explicit["sent"], true, "{explicit}");
}

/// answer_worker_permission：decision 只认 allow / deny；调用方必须是有 TaskBinding 的会话；
/// 只有请求所属 leader 能答，答过一次就不能再答；deny 不给理由时默认「超出任务范围」。
#[tokio::test]
async fn answer_worker_permission_routes_verdicts_to_the_held_request() {
    let c = collab();
    let handler = c.handler();
    let answer = |request_id: &str, decision: &str| {
        params::<McpAnswerWorkerPermissionParams>(
            serde_json::json!({ "requestId": request_id, "decision": decision }),
        )
    };

    let bad = json(
        &handler
            .answer_worker_permission(answer("r", "maybe"), caller("leader-launch"))
            .await,
    );
    assert_eq!(
        bad,
        serde_json::json!({ "error": "decision 只能是 allow 或 deny，收到 maybe" })
    );

    c.app
        .state
        .launch_history_service
        .add_with_pty_session(
            "stranger-launch",
            "repo",
            "D:/repo",
            "stranger",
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
        .unwrap();
    let stranger = json(
        &handler
            .answer_worker_permission(answer("r", "allow"), caller("stranger-launch"))
            .await,
    );
    assert_eq!(
        stranger,
        serde_json::json!({ "error": "你不是 leader，不能审批" })
    );

    let request_id = worker_permissions::hold(&c.leader.id);
    let not_owner = json(
        &handler
            .answer_worker_permission(answer(&request_id, "allow"), caller("worker-launch"))
            .await,
    );
    assert_eq!(
        not_owner,
        serde_json::json!({ "error": "只有该 worker 的 leader 能审批这个请求" })
    );
    let ok = json(
        &handler
            .answer_worker_permission(answer(&request_id, " deny "), caller("leader-launch"))
            .await,
    );
    assert_eq!(ok, serde_json::json!({ "ok": true }));
    assert_eq!(
        worker_permissions::wait(&request_id, Duration::from_secs(1)).await,
        Some(worker_permissions::PermissionVerdict::Deny(
            "超出任务范围".to_string()
        ))
    );
    let again = json(
        &handler
            .answer_worker_permission(answer(&request_id, "allow"), caller("leader-launch"))
            .await,
    );
    assert_eq!(
        again,
        serde_json::json!({ "error": "这个请求已超时转给用户，或已经答过了" })
    );
}

/// retry_task：找不到绑定、重派链已满 3 次（熔断）都在进重派闸门之前返回错误。
#[tokio::test]
async fn retry_task_rejects_missing_bindings_and_trips_after_three_attempts() {
    let c = collab();
    let handler = c.handler();
    let retry = |id: &str| params::<McpRetryTaskParams>(serde_json::json!({ "bindingId": id }));

    let missing = json(&handler.retry_task(retry(" ghost ")).await);
    assert_eq!(
        missing,
        serde_json::json!({ "error": "task binding not found" })
    );

    // 三代重派链：third → second → first。
    let service = &c.app.state.task_binding_service;
    let mut previous: Option<String> = None;
    let mut last = String::new();
    for title in ["first", "second", "third"] {
        let created = json(
            &handler
                .create_task_binding(params(serde_json::json!({
                    "title": title, "projectPath": "D:/repo",
                })))
                .await,
        );
        let id = created["id"].as_str().unwrap().to_string();
        if let Some(prev) = &previous {
            service
                .update_patch(
                    &id,
                    serde_json::json!({ "metadata": { "ui": { "retryOf": prev } } }),
                )
                .unwrap();
        }
        previous = Some(id.clone());
        last = id;
    }
    let tripped = json(&handler.retry_task(retry(&last)).await);
    assert_eq!(tripped["attempts"], 3);
    assert!(
        tripped["error"]
            .as_str()
            .unwrap()
            .starts_with("已熔断：同一任务已失败 3 次"),
        "{tripped}"
    );
}

/// send_to_worker：空消息、无调用方身份、没给目标各有固定错误；leader 调用时空闲 worker 立刻送达，
/// 忙的 worker 进补投队列；结果 JSON 固定为 delivered / queued（failed 为空时省略）。
#[tokio::test]
async fn send_to_worker_delivers_idle_and_queues_busy_workers() {
    let c = collab();
    let handler = c.handler();
    let send = |message: &str| {
        params::<McpSendToWorkerParams>(serde_json::json!({
            "message": message, "workerSessionId": WORKER_SESSION,
        }))
    };

    let empty = json(
        &handler
            .send_to_worker(send(" "), caller("leader-launch"))
            .await,
    );
    assert_eq!(empty["error"], "message 不能为空");
    let anonymous = json(
        &handler
            .send_to_worker(send("go"), Extensions::default())
            .await,
    );
    assert_eq!(
        anonymous["error"],
        "拒绝 send_to_worker：调用方缺少 launchId 身份上下文"
    );

    let untargeted = json(
        &handler
            .send_to_worker(
                params(serde_json::json!({ "message": "go" })),
                caller("leader-launch"),
            )
            .await,
    );
    assert_eq!(untargeted["error"], "必须提供 workerSessionId 或 planId");

    let delivered = json(
        &handler
            .send_to_worker(send("start phase 2"), caller("leader-launch"))
            .await,
    );
    assert_eq!(
        delivered["delivered"],
        serde_json::json!([WORKER_SESSION]),
        "{delivered}"
    );
    assert_eq!(delivered["queued"], serde_json::json!([]));
    assert!(
        delivered.get("failed").is_none(),
        "failed 为空时省略：{delivered}"
    );
    let directives = submits_to(&c.backend, WORKER_SESSION);
    assert_eq!(directives.len(), 1);
    assert!(directives[0].contains("start phase 2"), "{}", directives[0]);

    let event =
        cc_panes_core::services::session_state_machine::parse_cc_pane_event_name("prompt-before")
            .unwrap();
    c.app.state.session_state_machine.on_event(
        WORKER_SESSION,
        &event,
        None,
        &serde_json::json!({}),
    );
    c.backend
        .set_status(WORKER_SESSION, SessionStatus::Thinking);
    let queued = json(
        &handler
            .send_to_worker(send("phase 3"), caller("leader-launch"))
            .await,
    );
    assert_eq!(
        queued["queued"],
        serde_json::json!([WORKER_SESSION]),
        "{queued}"
    );
    assert_eq!(submits_to(&c.backend, WORKER_SESSION).len(), 1, "忙时不写");
}

/// 一轮完整协作在各会话上的先后：worker 终态 → 自动汇报到 leader；leader 下发指令 → worker；
/// worker 再提问 → leader。每一步都在上一步落到终端之后。
#[tokio::test]
async fn auto_report_then_directive_then_question_arrive_in_order() {
    let c = collab();
    let handler = c.handler();

    handler
        .update_task_binding(params(serde_json::json!({
            "id": c.worker.id, "status": "completed", "completionSummary": "phase 1 done",
        })))
        .await;
    wait_for_submits(&c.backend, 1).await;
    handler
        .send_to_worker(
            params(serde_json::json!({
                "message": "phase 2 please", "workerSessionId": WORKER_SESSION,
            })),
            caller("leader-launch"),
        )
        .await;
    handler
        .ask_leader(
            params(serde_json::json!({ "question": "which branch?" })),
            caller("worker-launch"),
        )
        .await;

    let order: Vec<(String, &str)> = c
        .backend
        .submits()
        .into_iter()
        .map(|(session, text)| {
            let tag = if text.contains("phase 1 done") {
                "report"
            } else if text.contains("phase 2 please") {
                "directive"
            } else if text.contains("which branch?") {
                "question"
            } else {
                "other"
            };
            (session, tag)
        })
        .collect();
    assert_eq!(
        order,
        vec![
            (LEADER_SESSION.to_string(), "report"),
            (WORKER_SESSION.to_string(), "directive"),
            (LEADER_SESSION.to_string(), "question"),
        ]
    );
}

/// TaskBinding CRUD 与查询工具：非法 role 回落为默认；按会话反查；fields 投影只留 id 与
/// 所选字段；compact 截断长 prompt、丢 metadata；get_task_dispatch 与 get_task_status(bindingId)
/// 共用的 task_dispatch_status 输出一致；删除返回固定形状。
#[tokio::test]
async fn binding_crud_and_query_tools_keep_their_output_shapes() {
    let c = collab();
    let handler = c.handler();
    let created = json(
        &handler
            .create_task_binding(params(serde_json::json!({
                "title": "long one", "projectPath": "D:/repo", "role": "bogus",
                "sessionId": "s-long", "prompt": "字".repeat(250), "metadata": { "k": 1 },
            })))
            .await,
    );
    assert_eq!(created["role"], "task");
    let id = created["id"].as_str().unwrap().to_string();

    let found = json(
        &handler
            .find_task_binding_by_session(params(serde_json::json!({ "sessionId": "s-long" })))
            .await,
    );
    assert_eq!(found["id"], id.as_str());
    let none = handler
        .find_task_binding_by_session(params(serde_json::json!({ "sessionId": "nobody" })))
        .await;
    assert_eq!(none, "null");

    let projected = json(
        &handler
            .query_task_bindings(params(serde_json::json!({
                "sessionId": "s-long", "fields": [" status ", ""],
            })))
            .await,
    );
    assert_eq!(
        projected["items"],
        serde_json::json!([{ "id": id, "status": "pending" }])
    );
    let compact = json(
        &handler
            .query_task_bindings(params(serde_json::json!({
                "sessionId": "s-long", "compact": true,
            })))
            .await,
    );
    let item = &compact["items"][0];
    assert_eq!(
        item["prompt"],
        format!("{}…（共 250 字）", "字".repeat(200))
    );
    assert_eq!(item["metadata"], serde_json::Value::Null);

    let dispatch = handler
        .get_task_dispatch(params(serde_json::json!({ "bindingId": id })))
        .await;
    let status = handler.task_dispatch_status(&id);
    assert_eq!(dispatch, status);

    let deleted = json(
        &handler
            .delete_task_binding(params(serde_json::json!({ "id": id })))
            .await,
    );
    assert_eq!(
        deleted,
        serde_json::json!({ "success": true, "deleted": true, "id": id })
    );
}

/// plan 工具：leader / worker / child 登记后在协作关系里可见（默认 compact）；reconcile 经
/// 前端 panes 往返与后端活会话校准；plan 档案的 recent / search / archive 走 plan_archive_service。
#[tokio::test]
async fn plan_tools_register_reconcile_and_archive() {
    let c = collab();
    let handler = c.handler();
    let leader = json(
        &handler
            .register_plan_leader(params(serde_json::json!({
                "planPath": "D:/repo/.claude/plans/p.md", "projectPath": "D:/repo",
                "sessionId": "plan-leader", "prompt": "secret prompt",
            })))
            .await,
    );
    assert_eq!(leader["role"], "leader");
    let leader_id = leader["id"].as_str().unwrap().to_string();
    for (method, session) in [("worker", "plan-w1"), ("child", "plan-w2")] {
        let value = serde_json::json!({
            "leaderId": leader_id, "sessionId": session, "projectPath": "D:/repo",
        });
        let registered = json(&if method == "worker" {
            handler.register_plan_worker(params(value)).await
        } else {
            handler.register_plan_child(params(value)).await
        });
        assert_eq!(registered["role"], "worker", "{method}");
        assert_eq!(registered["parentId"], leader_id.as_str());
    }

    let collaboration = json(
        &handler
            .get_plan_collaboration(params(serde_json::json!({ "leaderId": leader_id })))
            .await,
    );
    let text = collaboration.to_string();
    assert!(
        text.contains("plan-w1") && text.contains("plan-w2"),
        "{text}"
    );
    assert!(!text.contains("secret prompt"), "默认 compact 不带 prompt");

    c.app.ui.reply_with("{\"panes\":[]}");
    c.backend.set_status("plan-leader", SessionStatus::Idle);
    let reconciled = handler
        .reconcile_plan_collaboration(params(serde_json::json!({ "leaderId": leader_id })))
        .await;
    assert!(!reconciled.starts_with("错误"), "{reconciled}");
    assert!(c
        .app
        .ui
        .emitted()
        .iter()
        .any(|emit| emit.event == events::QUERY_PANES));

    let plan_id = c
        .app
        .state
        .plan_archive_service
        .upsert_plan(cc_panes_core::models::plan::UpsertPlanRequest {
            task_binding_id: None,
            workspace_name: None,
            project_path: "D:/repo".to_string(),
            session_id: None,
            plan_path: "D:/repo/plan.md".to_string(),
            archived_path: "D:/archive/plan.md".to_string(),
            tag: cc_panes_core::models::plan::PlanTag {
                intent: Some("ship the split".to_string()),
                ..Default::default()
            },
        })
        .unwrap();
    let recent = json(
        &handler
            .list_recent_plans(params(serde_json::json!({ "projectPath": "D:/repo" })))
            .await,
    );
    assert_eq!(recent["plans"].as_array().unwrap().len(), 1);
    let search = json(
        &handler
            .search_plans(params(serde_json::json!({
                "sessionId": "s", "projectPath": "D:/repo", "keyword": "split",
            })))
            .await,
    );
    assert!(search["plans"].is_array());
    let archived = json(
        &handler
            .set_plan_archived(params(
                serde_json::json!({ "id": plan_id, "archived": true }),
            ))
            .await,
    );
    assert_eq!(archived, serde_json::json!({ "success": true }));
    let recent = json(
        &handler
            .list_recent_plans(params(serde_json::json!({ "projectPath": "D:/repo" })))
            .await,
    );
    assert_eq!(recent["plans"], serde_json::json!([]));
}
