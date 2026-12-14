//! 3.1 前置：workflow 驱动器的特征测试（桌面侧，真实的 `run_durable_dispatch`）。
//!
//! 锁住驱动器搬进 core 之前的行为：审批点（只通知一次、批准前不派发）、并发池、
//! 派发失败与子任务失败（含 create_workflow 自建父任务的收尾）、启动时的 claim 恢复
//! （释放 / 接管 / 判失败），以及驱动循环经唤醒器跑完整个工作流。
use super::super::test_support::*;
use super::*;
use cc_panes_core::models::task_binding::TaskBindingQuery;
use cc_panes_core::models::workflow::{
    WorkflowStageStatus, WorkflowStatus, WorkflowTask, WorkflowTaskStatus,
};
use cc_panes_core::services::workflow_driver::{advance_one, WORKFLOW_CHANGED_EVENT};
use std::time::Duration;

struct DriverApp {
    app: TestApp,
    backend: Arc<LaunchPromptTestBackend>,
    service: Arc<WorkflowService>,
    workflow_db: Arc<cc_panes_core::repository::Database>,
    project: String,
}

fn driver_app() -> DriverApp {
    let backend = Arc::new(LaunchPromptTestBackend::default());
    // 不等 10 秒的粘贴就绪轮询。
    backend
        .ready
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let mut app = AppState::for_test(backend.clone());
    let workflow_db = Arc::new(cc_panes_core::repository::Database::new_fallback().expect("db"));
    let service = Arc::new(WorkflowService::new(Arc::new(
        cc_panes_core::repository::WorkflowRepository::new(workflow_db.clone()),
    )));
    let late = service.clone();
    app.state.late_services.workflow = ports::Late::new(move || Some(late.clone()));
    let project = app.data_dir().join("repo");
    std::fs::create_dir_all(&project).expect("project dir");
    let project = project.to_string_lossy().to_string();
    let workspaces = &app.state.workspace_service;
    workspaces
        .create_workspace("alpha", None)
        .expect("workspace");
    workspaces.add_project("alpha", &project).expect("project");
    DriverApp {
        app,
        backend,
        service,
        workflow_db,
        project,
    }
}

impl DriverApp {
    async fn create(&self, mut body: Value) -> String {
        if body.get("parentBindingId").is_none() {
            body["projectPath"] = json!(self.project);
        }
        let params: McpCreateWorkflowParams = serde_json::from_value(body).expect("params");
        let created = McpToolHandler::new(self.app.state.clone())
            .create_workflow(Parameters(params), Extensions::default())
            .await;
        let created: Value = serde_json::from_str(&created)
            .unwrap_or_else(|_| panic!("create_workflow failed: {created}"));
        created["workflowId"].as_str().expect("id").to_string()
    }

    async fn advance(&self, id: &str) {
        advance_one(
            &desktop_workflow_driver(&self.app.state, self.service.clone()),
            id,
        )
        .await;
    }

    fn workflow(&self, id: &str) -> Workflow {
        self.service.get(id).expect("get").expect("workflow")
    }

    fn task(&self, id: &str, stage: usize, key: &str) -> WorkflowTask {
        self.workflow(id).stages[stage]
            .tasks
            .iter()
            .find(|task| task.key == key)
            .expect("task")
            .clone()
    }

    fn binding(&self, id: &str) -> TaskBinding {
        self.app
            .state
            .task_binding_service
            .get(id)
            .expect("get")
            .expect("binding")
    }

    fn children(&self, parent: &str) -> Vec<TaskBinding> {
        self.app
            .state
            .task_binding_service
            .query(TaskBindingQuery {
                parent_id: Some(parent.to_string()),
                ..Default::default()
            })
            .expect("query")
            .items
    }

    fn creates(&self) -> usize {
        self.backend.creates.lock().unwrap().len()
    }

    fn changed_events(&self) -> Vec<String> {
        self.app
            .ui
            .emitted()
            .into_iter()
            .filter(|emit| emit.event == WORKFLOW_CHANGED_EVENT)
            .map(|emit| emit.payload_json)
            .collect()
    }

    fn approvals(&self) -> Vec<crate::services::NotificationRequest> {
        self.app.notifier.trigger_requests.lock().unwrap().clone()
    }

    /// Worker 收尾（等同 update_task_binding）：子任务进入终态。
    fn finish_child(&self, binding_id: &str, status: TaskBindingStatus, summary: &str) {
        self.app
            .state
            .task_binding_service
            .update(
                binding_id,
                UpdateTaskBindingRequest {
                    status: Some(status),
                    completion_summary: Some(summary.to_string()),
                    ..Default::default()
                },
            )
            .expect("finish child");
    }

    fn running_child(&self, id: &str, stage: usize, key: &str) -> String {
        let task = self.task(id, stage, key);
        assert_eq!(task.status, WorkflowTaskStatus::Running, "{task:?}");
        task.binding_id.expect("binding id")
    }

    fn receipt_child(&self, parent: &str, job: &DispatchJob, session: Option<&str>) -> String {
        let bindings = &self.app.state.task_binding_service;
        let child = bindings
            .create(CreateTaskBindingRequest {
                title: "receipt".into(),
                role: Some(TaskBindingRole::Worker),
                parent_id: Some(parent.to_string()),
                plan_path: None,
                normalized_plan_path: None,
                prompt: None,
                session_id: None,
                resume_id: None,
                pane_id: None,
                tab_id: None,
                todo_id: None,
                workspace_name: None,
                project_path: self.project.clone(),
                cli_tool: Some("claude".into()),
                worker_kind: None,
                metadata: Some(job.receipt_metadata()),
            })
            .expect("receipt");
        if let Some(session) = session {
            bindings
                .update(
                    &child.id,
                    UpdateTaskBindingRequest {
                        session_id: Some(session.to_string()),
                        ..Default::default()
                    },
                )
                .expect("attach session");
        }
        child.id
    }
}

async fn eventually(what: &str, mut check: impl FnMut() -> bool) {
    for _ in 0..500 {
        if check() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("timed out waiting for {what}");
}

fn single_task(key: &str) -> Value {
    json!([{ "key": "only", "tasks": [{ "key": key, "prompt": "work" }] }])
}

#[tokio::test]
async fn approval_gate_blocks_dispatch_until_approved_and_notifies_once() {
    let d = driver_app();
    let wf = d
        .create(json!({ "title": "Ship it", "stages": [
            { "key": "plan", "tasks": [{ "key": "a", "prompt": "draft" }] },
            { "key": "ship", "requiresApproval": true,
              "tasks": [{ "key": "b", "prompt": "ship {{prev}}" }] },
        ]}))
        .await;

    // 第一阶段无审批：直接经持久化派发起子任务，子绑定挂在工作流下并带回执。
    d.advance(&wf).await;
    assert_eq!(d.creates(), 1);
    let a = d.running_child(&wf, 0, "a");
    let child = d.binding(&a);
    assert_eq!(child.parent_id.as_deref(), Some(wf.as_str()));
    assert_eq!(child.title, "plan · a");
    assert_eq!(
        child.metadata.as_ref().unwrap()["workflowTask"],
        // 世代 2：claim 时 1，启动前续期 +1（docs/121 3.1b）。
        json!({ "workflowId": wf, "stageIndex": 0, "taskKey": "a", "claimGeneration": 2 })
    );
    assert!(d.approvals().is_empty());
    assert_eq!(d.changed_events(), vec![json!({ "id": wf }).to_string()]);

    // 第一阶段完成 → 第二阶段进入审批：通知一次，不派发。
    d.finish_child(&a, TaskBindingStatus::Completed, "drafted");
    d.advance(&wf).await;
    assert_eq!(d.creates(), 1);
    assert_eq!(d.workflow(&wf).status, WorkflowStatus::WaitingApproval);
    assert_eq!(
        d.workflow(&wf).stages[1].status,
        WorkflowStageStatus::WaitingApproval
    );
    let approvals = d.approvals();
    assert_eq!(approvals.len(), 1);
    let request = &approvals[0];
    assert_eq!(request.kind, "workflow_approval");
    assert_eq!(request.title, "Workflow approval needed");
    assert_eq!(request.body.as_deref(), Some("Ship it · ship"));
    assert_eq!(request.source.as_deref(), Some("workflow"));
    assert_eq!(
        request.dedupe_key.as_deref(),
        Some(format!("workflow_approval:{wf}:1").as_str())
    );
    assert_eq!(d.changed_events().len(), 2);

    // 仍在等审批：再推进既不重复通知，也不发 workflow-changed。
    d.advance(&wf).await;
    assert_eq!(d.approvals().len(), 1);
    assert_eq!(d.creates(), 1);
    assert_eq!(d.changed_events().len(), 2);

    // 批准后才派发第二阶段。
    d.service
        .approve_stage(&wf, StageSelector::Key("ship".into()), "test")
        .expect("approve");
    d.advance(&wf).await;
    assert_eq!(d.creates(), 2);
    let b = d.running_child(&wf, 1, "b");
    assert_eq!(d.changed_events().len(), 3);

    // 全部完成：工作流 done，create_workflow 自建的父任务随之 completed。
    d.finish_child(&b, TaskBindingStatus::Completed, "shipped");
    d.advance(&wf).await;
    assert_eq!(d.workflow(&wf).status, WorkflowStatus::Done);
    let parent = d.binding(&wf);
    assert_eq!(parent.status, TaskBindingStatus::Completed);
    assert_eq!(parent.completion_summary.as_deref(), Some("workflow done"));
    assert_eq!(d.changed_events().len(), 4);
    assert_eq!(d.approvals().len(), 1);
}

#[tokio::test]
async fn pool_limit_caps_in_flight_tasks_per_pool() {
    let d = driver_app();
    let wf = d
        .create(
            json!({ "pools": { "p": 1 }, "stages": [{ "key": "s", "tasks": [
                { "key": "a", "prompt": "a", "pool": "p" },
                { "key": "b", "prompt": "b", "pool": "p" },
                { "key": "c", "prompt": "c" },
            ]}]}),
        )
        .await;

    // p 池上限 1：a 起、b 等；c 落在不限量的 claude 池里同时起。
    d.advance(&wf).await;
    assert_eq!(d.creates(), 2);
    let a = d.running_child(&wf, 0, "a");
    let c = d.running_child(&wf, 0, "c");
    assert_eq!(d.task(&wf, 0, "b").status, WorkflowTaskStatus::Pending);

    // a 还在跑：b 继续等。
    d.advance(&wf).await;
    assert_eq!(d.creates(), 2);
    assert_eq!(d.task(&wf, 0, "b").status, WorkflowTaskStatus::Pending);

    // a 完成腾出名额：b 起。
    d.finish_child(&a, TaskBindingStatus::Completed, "ok");
    d.advance(&wf).await;
    assert_eq!(d.creates(), 3);
    let b = d.running_child(&wf, 0, "b");
    assert_eq!(d.task(&wf, 0, "a").status, WorkflowTaskStatus::Done);

    d.finish_child(&b, TaskBindingStatus::Completed, "ok");
    d.finish_child(&c, TaskBindingStatus::Completed, "ok");
    d.advance(&wf).await;
    assert_eq!(d.workflow(&wf).status, WorkflowStatus::Done);
    assert_eq!(d.creates(), 3);
}

/// 派发失败只经运行中的驱动循环推进（不手动再推一轮）：本轮只记任务失败，
/// `dispatch_failed` 的唤醒触发下一轮，归约出工作流失败并收尾自建父任务。
#[tokio::test]
async fn dispatch_failure_fails_the_task_stage_workflow_and_owned_parent() {
    let d = driver_app();
    let (cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
    let handle = spawn_workflow_driver(d.app.state.clone(), cancel_rx, None).expect("driver");
    // 先让驱动器进入空闲等待：否则启动扫描与创建唤醒会把工作流排两次，掩盖缺失的失败唤醒。
    tokio::time::sleep(Duration::from_millis(50)).await;
    let wf = d
        .create(json!({ "stages": [{ "key": "s", "tasks": [
            { "key": "bad", "prompt": "x", "permissionMode": "bogus-mode" },
        ]}]}))
        .await;

    eventually("parent failed", || {
        d.binding(&wf).status == TaskBindingStatus::Failed
    })
    .await;
    assert_eq!(d.creates(), 0);
    assert!(d.children(&wf).is_empty(), "派发前校验失败不留子绑定");
    let task = d.task(&wf, 0, "bad");
    assert_eq!(task.status, WorkflowTaskStatus::Failed);
    let error = task.error.expect("error");
    assert!(error.starts_with("错误: "), "{error}");
    assert!(task.binding_id.is_none());
    let workflow = d.workflow(&wf);
    assert_eq!(workflow.status, WorkflowStatus::Failed);
    let stage_error = format!("task 'bad' failed: {error}");
    assert_eq!(
        workflow.stages[0].error.as_deref(),
        Some(stage_error.as_str())
    );
    assert_eq!(
        d.binding(&wf).completion_summary.as_deref(),
        Some(stage_error.as_str())
    );
    eventually("both passes announced", || d.changed_events().len() == 2).await;

    cancel_tx.send(true).unwrap();
    tokio::time::timeout(Duration::from_secs(5), handle)
        .await
        .expect("driver stops on cancel")
        .expect("driver task");
    assert_eq!(d.changed_events().len(), 2);
}

#[tokio::test]
async fn child_failure_stops_later_stages_and_fails_owned_parent() {
    let d = driver_app();
    let wf = d
        .create(json!({ "stages": [
            { "key": "one", "tasks": [{ "key": "a", "prompt": "a" }] },
            { "key": "two", "tasks": [{ "key": "b", "prompt": "b" }] },
        ]}))
        .await;
    d.advance(&wf).await;
    let a = d.running_child(&wf, 0, "a");
    d.finish_child(&a, TaskBindingStatus::Failed, "boom");
    d.advance(&wf).await;

    let workflow = d.workflow(&wf);
    assert_eq!(workflow.status, WorkflowStatus::Failed);
    assert_eq!(
        workflow.stages[0].error.as_deref(),
        Some("task 'a' failed: boom")
    );
    assert_eq!(
        workflow.stages[1].tasks[0].status,
        WorkflowTaskStatus::Pending
    );
    assert_eq!(d.creates(), 1);
    let parent = d.binding(&wf);
    assert_eq!(parent.status, TaskBindingStatus::Failed);
    assert_eq!(
        parent.completion_summary.as_deref(),
        Some("task 'a' failed: boom")
    );

    // 已终结的工作流再推进：父任务不再被改写，也不再发事件。
    d.app
        .state
        .task_binding_service
        .update(
            &wf,
            UpdateTaskBindingRequest {
                completion_summary: Some("edited by user".into()),
                ..Default::default()
            },
        )
        .unwrap();
    let events = d.changed_events().len();
    d.advance(&wf).await;
    assert_eq!(
        d.binding(&wf).completion_summary.as_deref(),
        Some("edited by user")
    );
    assert_eq!(d.changed_events().len(), events);
}

#[tokio::test]
async fn caller_supplied_parent_is_not_finished_by_the_workflow() {
    let d = driver_app();
    let parent = d
        .app
        .state
        .task_binding_service
        .create(CreateTaskBindingRequest {
            title: "mine".into(),
            role: Some(TaskBindingRole::Task),
            parent_id: None,
            plan_path: None,
            normalized_plan_path: None,
            prompt: None,
            session_id: None,
            resume_id: None,
            pane_id: None,
            tab_id: None,
            todo_id: None,
            workspace_name: None,
            project_path: d.project.clone(),
            cli_tool: None,
            worker_kind: None,
            metadata: None,
        })
        .unwrap();
    let wf = d
        .create(json!({ "parentBindingId": parent.id, "stages": single_task("a") }))
        .await;
    assert_eq!(wf, parent.id);
    d.advance(&wf).await;
    let a = d.running_child(&wf, 0, "a");
    d.finish_child(&a, TaskBindingStatus::Completed, "ok");
    d.advance(&wf).await;
    assert_eq!(d.workflow(&wf).status, WorkflowStatus::Done);
    let after = d.binding(&wf);
    assert_eq!(after.status, parent.status);
    assert_eq!(after.completion_summary, parent.completion_summary);
}

/// 进程崩在「已 claim、未回执」时留下的三种 claimed 任务，驱动器启动时先恢复再派发。
#[tokio::test]
async fn driver_recovers_claims_before_dispatching() {
    let d = driver_app();
    let release = d.create(json!({ "stages": single_task("r") })).await;
    let adopt = d.create(json!({ "stages": single_task("a") })).await;
    let fail = d.create(json!({ "stages": single_task("f") })).await;
    let bindings = d.app.state.task_binding_service.clone();
    let mut jobs = Vec::new();
    for id in [&release, &adopt, &fail] {
        let outcome = d.service.advance(id, &bindings).unwrap().unwrap();
        assert_eq!(outcome.jobs.len(), 1);
        jobs.push(outcome.jobs[0].clone());
    }
    let adopted = d.receipt_child(&adopt, &jobs[1], Some("pty-adopted"));
    let orphan = d.receipt_child(&fail, &jobs[2], None);
    for (id, key) in [(&release, "r"), (&adopt, "a"), (&fail, "f")] {
        assert_eq!(d.task(id, 0, key).status, WorkflowTaskStatus::Claimed);
    }

    let (cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
    let handle = spawn_workflow_driver(d.app.state.clone(), cancel_rx, None).expect("driver");

    // 桌面是唯一的驱动器，启动恢复是独占的（docs/121 3.1b）：刚 claim 的任务也立即处理。
    // 无回执 → 放回 pending 后重新派发；有回执且有会话 → 接管不重派；有回执无会话 → 判失败。
    eventually("release re-dispatched", || {
        d.task(&release, 0, "r").status == WorkflowTaskStatus::Running
    })
    .await;
    eventually("fail recovered", || {
        d.workflow(&fail).status == WorkflowStatus::Failed
    })
    .await;
    let adopted_task = d.task(&adopt, 0, "a");
    assert_eq!(adopted_task.status, WorkflowTaskStatus::Running);
    assert_eq!(adopted_task.binding_id.as_deref(), Some(adopted.as_str()));
    let failed_task = d.task(&fail, 0, "f");
    assert_eq!(failed_task.status, WorkflowTaskStatus::Failed);
    assert_eq!(failed_task.binding_id.as_deref(), Some(orphan.as_str()));
    assert_eq!(
        failed_task.error.as_deref(),
        Some("interrupted during launch")
    );
    assert_eq!(d.creates(), 1, "只有被释放的那个任务重新派发");

    // 接管的子任务完成后经终态观察器唤醒驱动器。
    d.finish_child(&adopted, TaskBindingStatus::Completed, "ok");
    eventually("adopted workflow done", || {
        d.workflow(&adopt).status == WorkflowStatus::Done
    })
    .await;

    cancel_tx.send(true).unwrap();
    tokio::time::timeout(Duration::from_secs(5), handle)
        .await
        .expect("driver stops on cancel")
        .expect("driver task");
}

/// 驱动循环：创建、子任务终态、批准都经唤醒器推进，直到工作流完成。
#[tokio::test]
async fn running_driver_completes_a_workflow_through_its_wakers() {
    let d = driver_app();
    let (cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
    let handle = spawn_workflow_driver(d.app.state.clone(), cancel_rx, None).expect("driver");

    let wf = d
        .create(json!({ "title": "Loop", "pools": { "p": 1 }, "stages": [
            { "key": "build", "tasks": [
                { "key": "x", "prompt": "x", "pool": "p" },
                { "key": "y", "prompt": "y", "pool": "p" },
            ]},
            { "key": "ship", "requiresApproval": true, "tasks": [{ "key": "z", "prompt": "z" }] },
        ]}))
        .await;
    eventually("x dispatched", || {
        d.task(&wf, 0, "x").status == WorkflowTaskStatus::Running
    })
    .await;
    assert_eq!(d.task(&wf, 0, "y").status, WorkflowTaskStatus::Pending);
    let x = d.running_child(&wf, 0, "x");
    d.finish_child(&x, TaskBindingStatus::Completed, "ok");
    eventually("y dispatched", || {
        d.task(&wf, 0, "y").status == WorkflowTaskStatus::Running
    })
    .await;
    let y = d.running_child(&wf, 0, "y");
    d.finish_child(&y, TaskBindingStatus::Completed, "ok");
    eventually("approval requested", || d.approvals().len() == 1).await;
    assert_eq!(d.creates(), 2);

    d.service
        .approve_stage(&wf, StageSelector::Index(1), "test")
        .expect("approve");
    eventually("z dispatched", || {
        d.task(&wf, 1, "z").status == WorkflowTaskStatus::Running
    })
    .await;
    let z = d.running_child(&wf, 1, "z");
    d.finish_child(&z, TaskBindingStatus::Completed, "ok");
    eventually("workflow done", || {
        d.workflow(&wf).status == WorkflowStatus::Done
    })
    .await;
    eventually("parent completed", || {
        d.binding(&wf).status == TaskBindingStatus::Completed
    })
    .await;
    assert_eq!(d.creates(), 3);
    assert_eq!(d.approvals().len(), 1);

    cancel_tx.send(true).unwrap();
    tokio::time::timeout(Duration::from_secs(5), handle)
        .await
        .expect("driver stops on cancel")
        .expect("driver task");
}

/// 3.1b 第三轮第 1 条：持久派发在启动会话之前把回执绑定记到任务行上（之后改写
/// metadata 也不影响恢复）；claim 已被续期走的旧 job 不会启动会话。
#[tokio::test]
async fn durable_dispatch_records_the_receipt_before_launch_and_refuses_a_lost_claim() {
    let d = driver_app();
    let wf = d
        .create(json!({ "stages": [{ "key": "s", "tasks": [
            { "key": "a", "prompt": "a" },
            { "key": "b", "prompt": "b" },
        ]}]}))
        .await;
    let bindings = d.app.state.task_binding_service.clone();
    let mut jobs = d.service.advance(&wf, &bindings).unwrap().unwrap().jobs;
    assert_eq!(jobs.len(), 2);
    let receipt_of = |key: &str| -> Option<String> {
        d.workflow_db
            .connection()
            .expect("conn")
            .query_row(
                "SELECT receipt_binding_id FROM workflow_tasks WHERE task_key = ?1",
                [key],
                |row| row.get(0),
            )
            .expect("row")
    };

    let a = jobs.remove(0);
    let response = McpToolHandler::new(d.app.state.clone())
        .run_durable_dispatch(launch_params_for(&a).unwrap(), Extensions::default())
        .await;
    let child = binding_id_from_response(&response).unwrap_or_else(|| panic!("{response}"));
    assert_eq!(receipt_of("a"), Some(child));
    assert_eq!(d.creates(), 1);

    let stale = jobs.remove(0);
    let mut renewed = stale.clone();
    assert!(d.service.renew_claim(&mut renewed).unwrap());
    let response = McpToolHandler::new(d.app.state.clone())
        .run_durable_dispatch(launch_params_for(&stale).unwrap(), Extensions::default())
        .await;
    assert!(
        binding_id_from_response(&response).is_none(),
        "lost claim launched: {response}"
    );
    assert_eq!(d.creates(), 1, "no session for a lost claim");
    assert_eq!(receipt_of("b"), None);
}

#[path = "workflow_fencing_e2e_tests.rs"]
mod fencing;
