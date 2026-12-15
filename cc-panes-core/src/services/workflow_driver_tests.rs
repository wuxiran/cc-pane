//! The driver against fake ports (docs/121 §3.1): approval gate, concurrency
//! pool, dispatch / child failure, claim recovery and the full driver loop.
use super::*;
use crate::models::task_binding::{CreateTaskBindingRequest, TaskBinding, TaskBindingQuery};
use crate::models::workflow::{
    StageSelector, WorkflowStageStatus, WorkflowTask, WorkflowTaskStatus,
};
use crate::repository::{Database, TaskBindingRepository, WorkflowRepository};
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

/// Creates the child binding (with the job's receipt) the way durable dispatch does.
struct FakeDispatcher {
    bindings: Arc<TaskBindingService>,
    workflows: Arc<WorkflowService>,
    jobs: Mutex<Vec<DispatchJob>>,
    /// task key → failure reason.
    failures: Mutex<HashMap<String, String>>,
    /// When set, every launch waits for a permit (a launch that takes a while).
    gate: Mutex<Option<Arc<tokio::sync::Semaphore>>>,
    /// When set, every launch takes this long.
    delay: Mutex<Option<Duration>>,
    /// Children finish as soon as they start.
    finish: std::sync::atomic::AtomicBool,
}

impl WorkflowDispatcher for FakeDispatcher {
    fn dispatch<'a>(&'a self, job: &'a DispatchJob) -> DispatchFuture<'a> {
        Box::pin(async move {
            self.jobs.lock().unwrap().push(job.clone());
            let gate = self.gate.lock().unwrap().clone();
            if let Some(gate) = gate {
                gate.acquire().await.unwrap().forget();
            }
            let delay = *self.delay.lock().unwrap();
            if let Some(delay) = delay {
                tokio::time::sleep(delay).await;
            }
            let status = if self.finish.load(std::sync::atomic::Ordering::SeqCst) {
                TaskBindingStatus::Completed
            } else {
                TaskBindingStatus::Running
            };
            if let Some(reason) = self.failures.lock().unwrap().get(&job.task_key) {
                return Err(reason.clone());
            }
            let child = child_binding(
                &self.bindings,
                &job.workflow_id,
                &format!("{} · {}", job.stage_key, job.task_key),
                Some(job.receipt_metadata()),
            );
            // Port contract: record the receipt before any session starts.
            match self
                .workflows
                .bind_receipt(&job.receipt_metadata(), &child.id, None)
            {
                Ok(Some(true)) => {}
                other => return Err(format!("receipt not recorded: {other:?}")),
            }
            let child = self
                .bindings
                .update(
                    &child.id,
                    UpdateTaskBindingRequest {
                        session_id: Some(format!("pty-{}", job.task_key)),
                        status: Some(status),
                        ..Default::default()
                    },
                )
                .map_err(|error| error.to_string())?;
            Ok(child.id)
        })
    }
}

#[derive(Default)]
struct RecordingNotifier {
    notices: Mutex<Vec<WorkflowNotice>>,
    error: Mutex<Option<String>>,
}

impl WorkflowNotifier for RecordingNotifier {
    fn notify(&self, notice: &WorkflowNotice) -> Result<(), String> {
        self.notices.lock().unwrap().push(notice.clone());
        match self.error.lock().unwrap().clone() {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }
}

#[derive(Default)]
struct RecordingEmitter {
    events: Mutex<Vec<(String, Value)>>,
}

impl EventEmitter for RecordingEmitter {
    fn emit(&self, event: &str, payload: Value) -> anyhow::Result<()> {
        self.events
            .lock()
            .unwrap()
            .push((event.to_string(), payload));
        Ok(())
    }
}

struct Fixture {
    db: Arc<Database>,
    driver: WorkflowDriver,
    dispatcher: Arc<FakeDispatcher>,
    notifier: Arc<RecordingNotifier>,
    emitter: Arc<RecordingEmitter>,
}

fn fixture() -> Fixture {
    let db = Arc::new(Database::new_in_memory().unwrap());
    let bindings = Arc::new(TaskBindingService::new(Arc::new(
        TaskBindingRepository::new(db.clone()),
    )));
    let workflows = Arc::new(WorkflowService::new(Arc::new(WorkflowRepository::new(
        db.clone(),
    ))));
    let dispatcher = Arc::new(FakeDispatcher {
        bindings: bindings.clone(),
        workflows: workflows.clone(),
        jobs: Mutex::default(),
        failures: Mutex::default(),
        gate: Mutex::default(),
        delay: Mutex::default(),
        finish: Default::default(),
    });
    let notifier = Arc::new(RecordingNotifier::default());
    let emitter = Arc::new(RecordingEmitter::default());
    Fixture {
        db,
        driver: WorkflowDriver {
            workflows,
            bindings,
            dispatcher: dispatcher.clone(),
            notifier: notifier.clone(),
            emitter: emitter.clone(),
        },
        dispatcher,
        notifier,
        emitter,
    }
}

fn child_binding(
    bindings: &TaskBindingService,
    parent: &str,
    title: &str,
    metadata: Option<Value>,
) -> TaskBinding {
    bindings
        .create(CreateTaskBindingRequest {
            title: title.into(),
            role: None,
            parent_id: Some(parent.to_string()),
            plan_path: None,
            normalized_plan_path: None,
            prompt: None,
            session_id: None,
            resume_id: None,
            pane_id: None,
            tab_id: None,
            todo_id: None,
            project_path: "/repo".into(),
            workspace_name: None,
            cli_tool: None,
            worker_kind: None,
            metadata,
        })
        .unwrap()
}

impl Fixture {
    /// Parent binding + workflow; `owned` mirrors what create_workflow records.
    fn create(&self, owned: bool, title: &str, body: Value) -> String {
        let bindings = &self.driver.bindings;
        let parent = bindings
            .create(CreateTaskBindingRequest {
                title: title.into(),
                role: None,
                parent_id: None,
                plan_path: None,
                normalized_plan_path: None,
                prompt: None,
                session_id: None,
                resume_id: None,
                pane_id: None,
                tab_id: None,
                todo_id: None,
                project_path: "/repo".into(),
                workspace_name: None,
                cli_tool: None,
                worker_kind: None,
                metadata: owned.then(|| json!({ WORKFLOW_OWNED_KEY: true })),
            })
            .unwrap();
        bindings
            .update(
                &parent.id,
                UpdateTaskBindingRequest {
                    status: Some(TaskBindingStatus::Running),
                    ..Default::default()
                },
            )
            .unwrap();
        let mut request = body;
        request["workflowId"] = json!(parent.id);
        self.driver
            .workflows
            .create(serde_json::from_value(request).unwrap())
            .unwrap();
        parent.id
    }

    async fn advance(&self, id: &str) {
        advance_one(&self.driver, id).await;
    }

    fn workflow(&self, id: &str) -> Workflow {
        self.driver.workflows.get(id).unwrap().unwrap()
    }

    fn task(&self, id: &str, stage: usize, key: &str) -> WorkflowTask {
        self.workflow(id).stages[stage]
            .tasks
            .iter()
            .find(|task| task.key == key)
            .unwrap()
            .clone()
    }

    fn running_child(&self, id: &str, stage: usize, key: &str) -> String {
        let task = self.task(id, stage, key);
        assert_eq!(task.status, WorkflowTaskStatus::Running, "{task:?}");
        task.binding_id.expect("binding id")
    }

    fn binding(&self, id: &str) -> TaskBinding {
        self.driver.bindings.get(id).unwrap().unwrap()
    }

    fn finish(&self, id: &str, status: TaskBindingStatus, summary: &str) {
        self.driver
            .bindings
            .update(
                id,
                UpdateTaskBindingRequest {
                    status: Some(status),
                    completion_summary: Some(summary.into()),
                    ..Default::default()
                },
            )
            .unwrap();
    }

    fn dispatched(&self) -> Vec<String> {
        self.dispatcher
            .jobs
            .lock()
            .unwrap()
            .iter()
            .map(|job| format!("{}.{}", job.stage_key, job.task_key))
            .collect()
    }

    fn notices(&self) -> Vec<WorkflowNotice> {
        self.notifier.notices.lock().unwrap().clone()
    }

    fn events(&self) -> Vec<(String, Value)> {
        self.emitter.events.lock().unwrap().clone()
    }

    fn fail_dispatch(&self, key: &str, reason: &str) {
        self.dispatcher
            .failures
            .lock()
            .unwrap()
            .insert(key.into(), reason.into());
    }

    fn children(&self, parent: &str) -> Vec<TaskBinding> {
        self.driver
            .bindings
            .query(TaskBindingQuery {
                parent_id: Some(parent.to_string()),
                ..Default::default()
            })
            .unwrap()
            .items
    }

    /// Wire wakers like the desktop's spawn_workflow_driver and start the loop
    /// with the desktop's exclusive startup recovery.
    fn spawn(
        &self,
    ) -> (
        tokio::sync::watch::Sender<bool>,
        tokio::task::JoinHandle<()>,
    ) {
        self.spawn_with(RecoveryMode::ExclusiveStartup)
    }

    fn spawn_with(
        &self,
        startup: RecoveryMode,
    ) -> (
        tokio::sync::watch::Sender<bool>,
        tokio::task::JoinHandle<()>,
    ) {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel::<String>();
        let waker = tx.clone();
        self.driver.workflows.set_waker(Arc::new(move |id: &str| {
            let _ = waker.send(id.to_string());
        }));
        self.driver
            .bindings
            .set_terminal_observer(Arc::new(move |binding: &TaskBinding| {
                if let Some(parent) = &binding.parent_id {
                    let _ = tx.send(parent.clone());
                }
            }));
        let (cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
        let handle = tokio::spawn(run_driver(self.driver.clone(), rx, cancel_rx, startup));
        (cancel_tx, handle)
    }
}

fn changed(id: &str) -> (String, Value) {
    (WORKFLOW_CHANGED_EVENT.to_string(), json!({ "id": id }))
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

async fn stop(cancel: tokio::sync::watch::Sender<bool>, handle: tokio::task::JoinHandle<()>) {
    cancel.send(true).unwrap();
    tokio::time::timeout(Duration::from_secs(5), handle)
        .await
        .expect("driver stops on cancel")
        .unwrap();
}

#[tokio::test]
async fn approval_gate_blocks_dispatch_and_notifies_once() {
    let f = fixture();
    let wf = f.create(
        true,
        "Ship it",
        json!({ "stages": [
            { "key": "plan", "tasks": [{ "key": "a", "prompt": "draft" }] },
            { "key": "ship", "requiresApproval": true,
              "tasks": [{ "key": "b", "prompt": "ship {{prev}}" }] },
        ]}),
    );

    f.advance(&wf).await;
    assert_eq!(f.dispatched(), ["plan.a"]);
    let a = f.running_child(&wf, 0, "a");
    assert_eq!(f.events(), [changed(&wf)]);
    assert!(f.notices().is_empty());

    f.finish(&a, TaskBindingStatus::Completed, "drafted");
    f.advance(&wf).await;
    assert_eq!(f.workflow(&wf).status, WorkflowStatus::WaitingApproval);
    assert_eq!(
        f.workflow(&wf).stages[1].status,
        WorkflowStageStatus::WaitingApproval
    );
    assert_eq!(f.dispatched(), ["plan.a"]);
    assert_eq!(
        f.notices(),
        [WorkflowNotice {
            kind: "workflow_approval",
            title: "Workflow approval needed",
            body: "Ship it · ship".into(),
            source: "workflow",
            dedupe_key: format!("workflow_approval:{wf}:1"),
        }]
    );
    assert_eq!(f.events().len(), 2);

    // Still waiting: no second notice, no event, no dispatch.
    f.advance(&wf).await;
    assert_eq!(f.notices().len(), 1);
    assert_eq!(f.events().len(), 2);
    assert_eq!(f.dispatched().len(), 1);

    f.driver
        .workflows
        .approve_stage(&wf, StageSelector::Key("ship".into()), "test")
        .unwrap();
    f.advance(&wf).await;
    assert_eq!(f.dispatched(), ["plan.a", "ship.b"]);
    let jobs = f.dispatcher.jobs.lock().unwrap().clone();
    // The dispatcher receives the rendered prompt, not the template.
    assert!(
        jobs[1].prompt.starts_with("ship ") && !jobs[1].prompt.contains("{{"),
        "{}",
        jobs[1].prompt
    );
    let b = f.running_child(&wf, 1, "b");

    f.finish(&b, TaskBindingStatus::Completed, "shipped");
    f.advance(&wf).await;
    assert_eq!(f.workflow(&wf).status, WorkflowStatus::Done);
    let parent = f.binding(&wf);
    assert_eq!(parent.status, TaskBindingStatus::Completed);
    assert_eq!(parent.completion_summary.as_deref(), Some("workflow done"));
    assert_eq!(f.events(), vec![changed(&wf); 4]);
}

#[tokio::test]
async fn orphaned_workflow_fails_silently_and_notifier_errors_are_swallowed() {
    let f = fixture();
    *f.notifier.error.lock().unwrap() = Some("no display".into());
    let wf = f.create(
        true,
        "Parent",
        json!({ "stages": [{ "key": "gate", "requiresApproval": true,
                             "tasks": [{ "key": "x", "prompt": "x" }] }]}),
    );
    // Parent gone: the workflow fails as an orphan, no notice.
    f.driver.bindings.delete(&wf).unwrap();
    f.advance(&wf).await;
    assert!(f.notices().is_empty());
    assert_eq!(f.workflow(&wf).status, WorkflowStatus::Failed);

    let wf = f.create(
        false,
        "Parent",
        json!({ "stages": [{ "key": "gate", "requiresApproval": true,
                             "tasks": [{ "key": "x", "prompt": "x" }] }]}),
    );
    f.advance(&wf).await;
    let notices = f.notices();
    assert_eq!(notices.len(), 1);
    assert_eq!(notices[0].body, "Parent · gate");
    // A failing notifier does not stop the pass: the change is still announced.
    assert_eq!(f.events().last(), Some(&changed(&wf)));
    assert_eq!(f.workflow(&wf).status, WorkflowStatus::WaitingApproval);
}

#[tokio::test]
async fn pool_limit_caps_in_flight_tasks_per_pool() {
    let f = fixture();
    let wf = f.create(
        true,
        "Pool",
        json!({ "pools": { "p": 1 }, "stages": [{ "key": "s", "tasks": [
            { "key": "a", "prompt": "a", "pool": "p" },
            { "key": "b", "prompt": "b", "pool": "p" },
            { "key": "c", "prompt": "c" },
        ]}]}),
    );
    f.advance(&wf).await;
    assert_eq!(f.dispatched(), ["s.a", "s.c"]);
    assert_eq!(f.task(&wf, 0, "b").status, WorkflowTaskStatus::Pending);

    f.advance(&wf).await;
    assert_eq!(f.dispatched().len(), 2);

    let a = f.running_child(&wf, 0, "a");
    f.finish(&a, TaskBindingStatus::Completed, "ok");
    f.advance(&wf).await;
    assert_eq!(f.dispatched(), ["s.a", "s.c", "s.b"]);
    let b = f.running_child(&wf, 0, "b");
    let c = f.running_child(&wf, 0, "c");
    f.finish(&b, TaskBindingStatus::Completed, "ok");
    f.finish(&c, TaskBindingStatus::Completed, "ok");
    f.advance(&wf).await;
    assert_eq!(f.workflow(&wf).status, WorkflowStatus::Done);
}

/// One pass only settles the failed task; the stage and workflow fail on the
/// pass that `dispatch_failed`'s wake-up triggers.
#[tokio::test]
async fn dispatch_failure_settles_only_the_task_in_its_own_pass() {
    let f = fixture();
    f.fail_dispatch("bad", "no runtime");
    let wf = f.create(
        true,
        "Fails",
        json!({ "stages": [{ "key": "s", "tasks": [{ "key": "bad", "prompt": "x" }] }] }),
    );
    f.advance(&wf).await;
    let task = f.task(&wf, 0, "bad");
    assert_eq!(task.status, WorkflowTaskStatus::Failed);
    assert_eq!(task.error.as_deref(), Some("no runtime"));
    assert!(task.binding_id.is_none());
    assert!(f.children(&wf).is_empty());
    assert_eq!(f.workflow(&wf).status, WorkflowStatus::Running);
    assert_eq!(f.binding(&wf).status, TaskBindingStatus::Running);
    assert_eq!(f.events(), [changed(&wf)]);
}

/// A handover refusal (nothing created) and a cleanly fenced launch do not fail
/// the task: the claim stays for recovery, which re-dispatches it.
#[tokio::test]
async fn handover_refusals_leave_the_claim_for_recovery() {
    let f = fixture();
    f.fail_dispatch("drained", DISPATCH_REFUSED_HANDOVER);
    f.fail_dispatch(
        "fenced",
        "错误: [LAUNCH_FENCED] epoch=3 launch fenced before_create: [ORCHESTRATOR_HANDOVER] launch refused before create: x; no session created",
    );
    let wf = f.create(
        true,
        "Handover",
        json!({ "stages": [{ "key": "s", "tasks": [
            { "key": "drained", "prompt": "x" },
            { "key": "fenced", "prompt": "x" },
        ] }] }),
    );
    f.advance(&wf).await;
    for key in ["drained", "fenced"] {
        let task = f.task(&wf, 0, key);
        assert_eq!(task.status, WorkflowTaskStatus::Claimed, "{key}: {task:?}");
        assert!(task.error.is_none(), "{key}");
    }
    assert_eq!(f.workflow(&wf).status, WorkflowStatus::Running);
    assert!(!dispatch_left_for_recovery("no runtime"));
    assert!(!dispatch_left_for_recovery(
        "错误: [LAUNCH_FENCED_UNCLEAN] epoch=3 launch fenced after_create: x"
    ));
}

/// The running loop alone carries a dispatch failure to a failed workflow and
/// parent: nothing advances it by hand.
#[tokio::test]
async fn dispatch_failure_fails_the_workflow_and_owned_parent_through_the_loop() {
    let f = fixture();
    f.fail_dispatch("bad", "no runtime");
    let (cancel, handle) = f.spawn();
    // Let the driver reach its idle wait first; otherwise the startup scan and the
    // creation wake-up queue the workflow twice and mask a missing failure wake-up.
    tokio::time::sleep(Duration::from_millis(50)).await;
    let wf = f.create(
        true,
        "Fails",
        json!({ "stages": [
            { "key": "s", "tasks": [{ "key": "bad", "prompt": "x" }] },
            { "key": "t", "tasks": [{ "key": "later", "prompt": "y" }] },
        ]}),
    );
    eventually("parent failed", || {
        f.binding(&wf).status == TaskBindingStatus::Failed
    })
    .await;
    let workflow = f.workflow(&wf);
    assert_eq!(workflow.status, WorkflowStatus::Failed);
    assert_eq!(
        workflow.stages[0].error.as_deref(),
        Some("task 'bad' failed: no runtime")
    );
    assert_eq!(f.dispatched(), ["s.bad"], "later stages never start");
    assert_eq!(
        f.binding(&wf).completion_summary.as_deref(),
        Some("task 'bad' failed: no runtime")
    );
    eventually("both passes announced", || f.events().len() == 2).await;
    stop(cancel, handle).await;
    assert_eq!(f.events(), vec![changed(&wf); 2]);
}

#[tokio::test]
async fn child_failure_fails_owned_parent_once_and_leaves_callers_parent_alone() {
    let f = fixture();
    let owned = f.create(
        true,
        "Owned",
        json!({ "stages": [
        { "key": "one", "tasks": [{ "key": "a", "prompt": "a" }] }]}),
    );
    let theirs = f.create(
        false,
        "Theirs",
        json!({ "stages": [
        { "key": "one", "tasks": [{ "key": "a", "prompt": "a" }] }]}),
    );
    for id in [&owned, &theirs] {
        f.advance(id).await;
        let a = f.running_child(id, 0, "a");
        f.finish(&a, TaskBindingStatus::Failed, "boom");
        f.advance(id).await;
        assert_eq!(f.workflow(id).status, WorkflowStatus::Failed);
    }
    let parent = f.binding(&owned);
    assert_eq!(parent.status, TaskBindingStatus::Failed);
    assert_eq!(
        parent.completion_summary.as_deref(),
        Some("task 'a' failed: boom")
    );
    let callers = f.binding(&theirs);
    assert_eq!(callers.status, TaskBindingStatus::Running);
    assert_eq!(callers.completion_summary, None);

    // A terminal workflow never rewrites its (already terminal) parent again.
    f.finish(&owned, TaskBindingStatus::Failed, "edited by user");
    let events = f.events().len();
    f.advance(&owned).await;
    assert_eq!(
        f.binding(&owned).completion_summary.as_deref(),
        Some("edited by user")
    );
    assert_eq!(f.events().len(), events);
}

/// Claims left by a crash between claim and receipt are resolved before any dispatch.
#[tokio::test]
async fn driver_recovers_claims_before_dispatching() {
    let f = fixture();
    let single =
        |key: &str| json!({ "stages": [{ "key": "s", "tasks": [{ "key": key, "prompt": "p" }] }] });
    let release = f.create(true, "R", single("r"));
    let adopt = f.create(true, "A", single("a"));
    let fail = f.create(true, "F", single("f"));
    let mut jobs = Vec::new();
    for id in [&release, &adopt, &fail] {
        let outcome = f
            .driver
            .workflows
            .advance(id, &f.driver.bindings)
            .unwrap()
            .unwrap();
        jobs.push(outcome.jobs[0].clone());
    }
    let adopted = child_binding(
        &f.driver.bindings,
        &adopt,
        "receipt",
        Some(jobs[1].receipt_metadata()),
    );
    f.driver
        .bindings
        .update(
            &adopted.id,
            UpdateTaskBindingRequest {
                session_id: Some("pty-live".into()),
                ..Default::default()
            },
        )
        .unwrap();
    let orphan = child_binding(
        &f.driver.bindings,
        &fail,
        "receipt",
        Some(jobs[2].receipt_metadata()),
    );

    let (cancel, handle) = f.spawn();
    eventually("release re-dispatched", || {
        f.task(&release, 0, "r").status == WorkflowTaskStatus::Running
    })
    .await;
    eventually("orphan failed", || {
        f.workflow(&fail).status == WorkflowStatus::Failed
    })
    .await;
    assert_eq!(
        f.dispatched(),
        ["s.r"],
        "only the released task is dispatched again"
    );
    let adopted_task = f.task(&adopt, 0, "a");
    assert_eq!(adopted_task.status, WorkflowTaskStatus::Running);
    assert_eq!(
        adopted_task.binding_id.as_deref(),
        Some(adopted.id.as_str())
    );
    let failed = f.task(&fail, 0, "f");
    assert_eq!(failed.binding_id.as_deref(), Some(orphan.id.as_str()));
    assert_eq!(failed.error.as_deref(), Some("interrupted during launch"));
    // Re-dispatching a released task changes nothing persisted in that pass
    // (the stage was already running) but is still announced.
    eventually("release announced", || {
        f.events().contains(&changed(&release))
    })
    .await;

    // The adopted child's terminal status wakes the driver through the observer.
    f.finish(&adopted.id, TaskBindingStatus::Completed, "ok");
    eventually("adopted workflow done", || {
        f.workflow(&adopt).status == WorkflowStatus::Done
    })
    .await;
    stop(cancel, handle).await;
}

/// Recovery runs before the first advance: a claim that recovery fails must stop
/// its stage before a sibling can be dispatched.
#[tokio::test]
async fn failed_recovery_stops_the_stage_before_siblings_dispatch() {
    let f = fixture();
    let wf = f.create(
        true,
        "Siblings",
        json!({ "stages": [{ "key": "s", "tasks": [
            { "key": "half", "prompt": "h" },
            { "key": "next", "prompt": "n" },
        ]}]}),
    );
    let outcome = f
        .driver
        .workflows
        .advance(&wf, &f.driver.bindings)
        .unwrap()
        .unwrap();
    // Crash: 'half' got a receipt but no session; 'next' was never claimed.
    child_binding(
        &f.driver.bindings,
        &wf,
        "receipt",
        Some(outcome.jobs[0].receipt_metadata()),
    );
    f.db.connection()
        .unwrap()
        .execute(
            "UPDATE workflow_tasks SET status = 'pending' WHERE task_key = 'next'",
            [],
        )
        .unwrap();

    let (cancel, handle) = f.spawn();
    eventually("workflow failed", || {
        f.workflow(&wf).status == WorkflowStatus::Failed
    })
    .await;
    assert!(f.dispatched().is_empty(), "{:?}", f.dispatched());
    assert_eq!(f.task(&wf, 0, "next").status, WorkflowTaskStatus::Pending);
    stop(cancel, handle).await;
}

/// A launch that takes a while: the claim stays claimed (no receipt, nothing
/// announced, its pool slot held), other woken work waits behind it, and a cancel
/// arriving mid-launch does not abandon it; the claim is still settled.
#[tokio::test]
async fn a_suspended_dispatch_holds_its_claim_and_finishes_before_cancel() {
    let f = fixture();
    let gate = Arc::new(tokio::sync::Semaphore::new(0));
    *f.dispatcher.gate.lock().unwrap() = Some(gate.clone());
    let (cancel, handle) = f.spawn();
    let wf = f.create(
        true,
        "Slow",
        json!({ "pools": { "p": 1 }, "stages": [{ "key": "s", "tasks": [
            { "key": "a", "prompt": "a", "pool": "p" },
            { "key": "b", "prompt": "b", "pool": "p" },
        ]}]}),
    );
    eventually("a handed to the dispatcher", || f.dispatched() == ["s.a"]).await;
    let a = f.task(&wf, 0, "a");
    assert_eq!(a.status, WorkflowTaskStatus::Claimed);
    assert!(a.binding_id.is_none());
    assert_eq!(f.task(&wf, 0, "b").status, WorkflowTaskStatus::Pending);
    assert!(f.events().is_empty(), "announced before the launch settled");

    // The driver is serial: a workflow woken now waits for the launch.
    let other = f.create(
        true,
        "Other",
        json!({ "stages": [{ "key": "o", "tasks": [{ "key": "x", "prompt": "x" }] }] }),
    );
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(f.dispatched(), ["s.a"]);

    cancel.send(true).unwrap();
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(
        !handle.is_finished(),
        "cancel must not abandon a launch in flight"
    );

    gate.add_permits(1);
    tokio::time::timeout(Duration::from_secs(5), handle)
        .await
        .expect("driver stops after the launch settles")
        .unwrap();
    let a = f.task(&wf, 0, "a");
    assert_eq!(a.status, WorkflowTaskStatus::Running);
    assert!(a.binding_id.is_some());
    assert_eq!(f.events(), [changed(&wf)]);
    // Cancellation is checked before the next workflow: `other` was never advanced.
    assert_eq!(f.task(&other, 0, "x").status, WorkflowTaskStatus::Pending);
    assert_eq!(f.dispatched(), ["s.a"]);
}

/// Without any wake-up, the safety tick rescans active workflows every 60 s.
/// The interval is pinned with literal seconds, not the production constant.
#[tokio::test(start_paused = true)]
async fn safety_tick_rescans_active_workflows_every_sixty_seconds() {
    let f = fixture();
    // No wakers installed and the wake channel stays silent.
    let (_wake, rx) = tokio::sync::mpsc::unbounded_channel::<String>();
    let (cancel, cancel_rx) = tokio::sync::watch::channel(false);
    let handle = tokio::spawn(run_driver(
        f.driver.clone(),
        rx,
        cancel_rx,
        RecoveryMode::ExclusiveStartup,
    ));
    tokio::time::sleep(Duration::from_secs(1)).await;
    let wf = f.create(
        true,
        "Quiet",
        json!({ "stages": [{ "key": "s", "tasks": [{ "key": "x", "prompt": "x" }] }] }),
    );

    tokio::time::sleep(Duration::from_secs(58)).await; // t = 59 s
    assert!(f.dispatched().is_empty(), "tick fired before 60 s");
    tokio::time::sleep(Duration::from_secs(2)).await; // t = 61 s
    eventually("tick picked the workflow up", || {
        f.task(&wf, 0, "x").status == WorkflowTaskStatus::Running
    })
    .await;
    assert_eq!(f.dispatched(), ["s.x"]);
    stop(cancel, handle).await;
}

/// The whole loop: creation, child completion and approval wake the driver.
#[tokio::test]
async fn running_driver_completes_a_workflow_through_its_wakers() {
    let f = fixture();
    let (cancel, handle) = f.spawn();
    let wf = f.create(
        true,
        "Loop",
        json!({ "pools": { "p": 1 }, "stages": [
            { "key": "build", "tasks": [
                { "key": "x", "prompt": "x", "pool": "p" },
                { "key": "y", "prompt": "y", "pool": "p" },
            ]},
            { "key": "ship", "requiresApproval": true, "tasks": [{ "key": "z", "prompt": "z" }] },
        ]}),
    );
    eventually("x dispatched", || f.dispatched() == ["build.x"]).await;
    let x = f.running_child(&wf, 0, "x");
    f.finish(&x, TaskBindingStatus::Completed, "ok");
    eventually("y dispatched", || f.dispatched().len() == 2).await;
    let y = f.running_child(&wf, 0, "y");
    f.finish(&y, TaskBindingStatus::Completed, "ok");
    eventually("approval requested", || f.notices().len() == 1).await;

    f.driver
        .workflows
        .approve_stage(&wf, StageSelector::Index(1), "test")
        .unwrap();
    eventually("z dispatched", || f.dispatched().len() == 3).await;
    let z = f.running_child(&wf, 1, "z");
    f.finish(&z, TaskBindingStatus::Completed, "ok");
    eventually("parent completed", || {
        f.binding(&wf).status == TaskBindingStatus::Completed
    })
    .await;
    assert_eq!(f.workflow(&wf).status, WorkflowStatus::Done);
    assert_eq!(f.dispatched(), ["build.x", "build.y", "ship.z"]);
    assert_eq!(f.notices().len(), 1);
    stop(cancel, handle).await;
}

#[tokio::test]
async fn driver_stops_when_its_wake_channel_closes() {
    let f = fixture();
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel::<String>();
    let (_cancel, cancel_rx) = tokio::sync::watch::channel(false);
    let handle = tokio::spawn(run_driver(
        f.driver.clone(),
        rx,
        cancel_rx,
        RecoveryMode::ExclusiveStartup,
    ));
    drop(tx);
    tokio::time::timeout(Duration::from_secs(5), handle)
        .await
        .expect("driver stops when every waker is gone")
        .unwrap();
}

/// Item 4: jobs of one pass launch serially. A queued job whose claim another
/// driver released and re-claimed meanwhile is not launched by this driver.
#[tokio::test]
async fn a_queued_job_whose_claim_was_taken_over_is_not_launched() {
    let f = fixture();
    let gate = Arc::new(tokio::sync::Semaphore::new(0));
    *f.dispatcher.gate.lock().unwrap() = Some(gate.clone());
    let (cancel, handle) = f.spawn();
    let wf = f.create(
        true,
        "Batch",
        json!({ "stages": [{ "key": "s", "tasks": [
            { "key": "a", "prompt": "a" },
            { "key": "b", "prompt": "b" },
        ]}]}),
    );
    eventually("a launching", || f.dispatched() == ["s.a"]).await;
    assert_eq!(f.task(&wf, 0, "b").status, WorkflowTaskStatus::Claimed);

    // Another driver's recovery released 'b' as stale and claimed it again.
    let repo = WorkflowRepository::new(f.db.clone());
    let stolen = repo
        .claimed_tasks()
        .unwrap()
        .into_iter()
        .find(|claim| claim.task_key == "b")
        .unwrap();
    assert!(repo
        .settle_claim(
            &wf,
            0,
            "b",
            stolen.generation,
            WorkflowTaskStatus::Pending,
            None,
            None
        )
        .unwrap());
    let other_generation = repo.claim_task(&wf, 0, "b").unwrap().unwrap();

    gate.add_permits(10);
    eventually("a running", || {
        f.task(&wf, 0, "a").status == WorkflowTaskStatus::Running
    })
    .await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(f.dispatched(), ["s.a"], "b launched twice");
    assert_eq!(
        repo.claimed_tasks().unwrap()[0].generation,
        other_generation,
        "the other driver's claim was touched"
    );
    stop(cancel, handle).await;
}

/// Item 7: a receipt that appears after startup is adopted by the safety tick and
/// announced exactly once, even when the same pass also advances the workflow.
#[tokio::test(start_paused = true)]
async fn tick_adoption_is_announced_once() {
    let f = fixture();
    let wf = f.create(
        true,
        "Adopt",
        json!({ "stages": [{ "key": "s", "tasks": [{ "key": "x", "prompt": "x" }] }] }),
    );
    // Another driver claimed 'x' and is launching it.
    let job = f
        .driver
        .workflows
        .advance(&wf, &f.driver.bindings)
        .unwrap()
        .unwrap()
        .jobs
        .remove(0);
    let (_wake, rx) = tokio::sync::mpsc::unbounded_channel::<String>();
    let (cancel, cancel_rx) = tokio::sync::watch::channel(false);
    // Shared: the claim belongs to another, live driver.
    let handle = tokio::spawn(run_driver(
        f.driver.clone(),
        rx,
        cancel_rx,
        RecoveryMode::Shared,
    ));
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(f.task(&wf, 0, "x").status, WorkflowTaskStatus::Claimed);
    assert!(f.events().is_empty(), "{:?}", f.events());

    // It launched and the child already finished, then that driver died.
    let child = child_binding(&f.driver.bindings, &wf, "x", Some(job.receipt_metadata()));
    f.driver
        .bindings
        .update(
            &child.id,
            UpdateTaskBindingRequest {
                session_id: Some("pty-x".into()),
                status: Some(TaskBindingStatus::Completed),
                ..Default::default()
            },
        )
        .unwrap();
    tokio::time::sleep(Duration::from_secs(60)).await;
    eventually("adopted and finished", || {
        f.workflow(&wf).status == WorkflowStatus::Done
    })
    .await;
    assert_eq!(
        f.task(&wf, 0, "x").binding_id.as_deref(),
        Some(child.id.as_str())
    );
    assert_eq!(f.events(), [changed(&wf)]);
    assert!(f.dispatched().is_empty());
    stop(cancel, handle).await;
}

/// Item 7: tick-time adoption of a child still running is announced on its own.
#[tokio::test(start_paused = true)]
async fn tick_adoption_of_a_running_child_is_announced() {
    let f = fixture();
    let wf = f.create(
        true,
        "Adopt",
        json!({ "stages": [{ "key": "s", "tasks": [{ "key": "x", "prompt": "x" }] }] }),
    );
    let job = f
        .driver
        .workflows
        .advance(&wf, &f.driver.bindings)
        .unwrap()
        .unwrap()
        .jobs
        .remove(0);
    // Another live driver is still launching this one: no receipt yet.
    let launching = f.create(
        true,
        "Launching",
        json!({ "stages": [{ "key": "l", "tasks": [{ "key": "y", "prompt": "y" }] }] }),
    );
    f.driver
        .workflows
        .advance(&launching, &f.driver.bindings)
        .unwrap()
        .unwrap();
    let (_wake, rx) = tokio::sync::mpsc::unbounded_channel::<String>();
    let (cancel, cancel_rx) = tokio::sync::watch::channel(false);
    // Shared: the claim belongs to another, live driver.
    let handle = tokio::spawn(run_driver(
        f.driver.clone(),
        rx,
        cancel_rx,
        RecoveryMode::Shared,
    ));
    tokio::time::sleep(Duration::from_secs(1)).await;
    let child = child_binding(&f.driver.bindings, &wf, "x", Some(job.receipt_metadata()));
    f.driver
        .bindings
        .update(
            &child.id,
            UpdateTaskBindingRequest {
                session_id: Some("pty-x".into()),
                status: Some(TaskBindingStatus::Running),
                ..Default::default()
            },
        )
        .unwrap();
    tokio::time::sleep(Duration::from_secs(60)).await;
    eventually("adopted", || {
        f.task(&wf, 0, "x").status == WorkflowTaskStatus::Running
    })
    .await;
    eventually("announced", || !f.events().is_empty()).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(f.events(), [changed(&wf)]);
    // The next tick advances it again with nothing changed: no second announcement.
    tokio::time::sleep(Duration::from_secs(61)).await;
    assert_eq!(f.events(), [changed(&wf)]);
    // Ticks are shared recovery: the fresh claim without a receipt is left alone.
    assert_eq!(
        f.task(&launching, 0, "y").status,
        WorkflowTaskStatus::Claimed
    );
    assert!(f.dispatched().is_empty(), "{:?}", f.dispatched());
    stop(cancel, handle).await;
}

/// Round 2 item 2: a workflow whose recovery fails part-way is not advanced
/// (its pending sibling must not launch before the sessionless receipt fails),
/// while the other workflows' recoveries stand and are announced. The next tick
/// completes it.
#[tokio::test(start_paused = true)]
async fn a_workflow_whose_recovery_failed_is_held_until_a_tick_completes_it() {
    let f = fixture();
    let wf = f.create(
        true,
        "Held",
        json!({ "stages": [{ "key": "s", "tasks": [
            { "key": "half", "prompt": "h" },
            { "key": "next", "prompt": "n" },
        ]}]}),
    );
    let outcome = f
        .driver
        .workflows
        .advance(&wf, &f.driver.bindings)
        .unwrap()
        .unwrap();
    child_binding(
        &f.driver.bindings,
        &wf,
        "receipt",
        Some(outcome.jobs[0].receipt_metadata()),
    );
    f.db.connection()
        .unwrap()
        .execute(
            "UPDATE workflow_tasks SET status = 'pending' WHERE task_key = 'next'",
            [],
        )
        .unwrap();
    let ok = f.create(
        true,
        "Fine",
        json!({ "stages": [{ "key": "o", "tasks": [{ "key": "live", "prompt": "l" }] }] }),
    );
    let job = f
        .driver
        .workflows
        .advance(&ok, &f.driver.bindings)
        .unwrap()
        .unwrap()
        .jobs
        .remove(0);
    let live = child_binding(
        &f.driver.bindings,
        &ok,
        "live",
        Some(job.receipt_metadata()),
    );
    f.driver
        .bindings
        .update(
            &live.id,
            UpdateTaskBindingRequest {
                session_id: Some("pty-live".into()),
                status: Some(TaskBindingStatus::Running),
                ..Default::default()
            },
        )
        .unwrap();
    f.db.connection()
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER broken BEFORE UPDATE ON workflow_tasks
             WHEN OLD.task_key = 'half'
             BEGIN SELECT RAISE(ABORT, 'injected'); END;",
        )
        .unwrap();

    let (cancel, handle) = f.spawn();
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(f.dispatched().is_empty(), "{:?}", f.dispatched());
    assert_eq!(f.task(&wf, 0, "half").status, WorkflowTaskStatus::Claimed);
    assert_eq!(f.task(&ok, 0, "live").status, WorkflowTaskStatus::Running);
    assert_eq!(f.events(), [changed(&ok)]);

    f.db.connection()
        .unwrap()
        .execute_batch("DROP TRIGGER broken;")
        .unwrap();
    tokio::time::sleep(Duration::from_secs(60)).await;
    eventually("held workflow recovered", || {
        f.workflow(&wf).status == WorkflowStatus::Failed
    })
    .await;
    assert!(f.dispatched().is_empty(), "{:?}", f.dispatched());
    assert_eq!(f.task(&wf, 0, "next").status, WorkflowTaskStatus::Pending);
    assert!(f.events().contains(&changed(&wf)));
    stop(cancel, handle).await;
}

/// Round 2 item 5: a driver that never runs out of woken work still recovers on
/// the safety tick.
#[tokio::test(start_paused = true)]
async fn the_safety_tick_recovers_even_while_dispatch_never_idles() {
    let f = fixture();
    *f.dispatcher.delay.lock().unwrap() = Some(Duration::from_secs(10));
    f.dispatcher
        .finish
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let other = f.create(
        true,
        "Other",
        json!({ "stages": [{ "key": "o", "tasks": [{ "key": "x", "prompt": "x" }] }] }),
    );
    // Another driver claimed 'x' and is launching it.
    let job = f
        .driver
        .workflows
        .advance(&other, &f.driver.bindings)
        .unwrap()
        .unwrap()
        .jobs
        .remove(0);
    let tasks: Vec<Value> = (0..16)
        .map(|i| json!({ "key": format!("t{i:02}"), "prompt": "p", "pool": "p" }))
        .collect();
    let busy = f.create(
        true,
        "Busy",
        json!({ "pools": { "p": 1 }, "stages": [{ "key": "s", "tasks": tasks }] }),
    );
    let (cancel, handle) = f.spawn_with(RecoveryMode::Shared);
    tokio::time::sleep(Duration::from_secs(1)).await;
    let child = child_binding(
        &f.driver.bindings,
        &other,
        "x",
        Some(job.receipt_metadata()),
    );
    f.driver
        .bindings
        .update(
            &child.id,
            UpdateTaskBindingRequest {
                session_id: Some("pty-x".into()),
                status: Some(TaskBindingStatus::Running),
                ..Default::default()
            },
        )
        .unwrap();

    tokio::time::sleep(Duration::from_secs(75)).await;
    assert_eq!(f.task(&other, 0, "x").status, WorkflowTaskStatus::Running);
    assert!(
        f.dispatched().len() < 16 && f.workflow(&busy).status == WorkflowStatus::Running,
        "the busy workflow should still be dispatching"
    );
    cancel.send(true).unwrap();
    *f.dispatcher.delay.lock().unwrap() = None;
    tokio::time::timeout(Duration::from_secs(30), handle)
        .await
        .expect("driver stops")
        .unwrap();
}

/// Round 2 item 2: when claimed rows cannot even be listed, nothing advances
/// until a later tick lists them.
#[tokio::test(start_paused = true)]
async fn nothing_advances_while_claims_cannot_be_listed() {
    let f = fixture();
    let broken = f.create(
        true,
        "Broken",
        json!({ "stages": [{ "key": "b", "tasks": [{ "key": "bad", "prompt": "b" }] }] }),
    );
    f.driver
        .workflows
        .advance(&broken, &f.driver.bindings)
        .unwrap()
        .unwrap();
    // A claimed row whose generation is not an integer breaks the listing only.
    f.db.connection()
        .unwrap()
        .execute(
            "UPDATE workflow_tasks SET claim_generation = 'garbled' WHERE task_key = 'bad'",
            [],
        )
        .unwrap();
    let wf = f.create(
        true,
        "Waiting",
        json!({ "stages": [{ "key": "s", "tasks": [{ "key": "x", "prompt": "x" }] }] }),
    );

    let (cancel, handle) = f.spawn();
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(f.dispatched().is_empty(), "{:?}", f.dispatched());
    assert_eq!(f.task(&wf, 0, "x").status, WorkflowTaskStatus::Pending);

    f.db.connection()
        .unwrap()
        .execute(
            "UPDATE workflow_tasks SET claim_generation = 1 WHERE task_key = 'bad'",
            [],
        )
        .unwrap();
    tokio::time::sleep(Duration::from_secs(60)).await;
    eventually("dispatched after the tick", || {
        f.dispatched().contains(&"s.x".to_string())
    })
    .await;
    stop(cancel, handle).await;
}

/// Round 3 item 4: once the workflow has failed (here: another writer), queued
/// siblings of the same pass are not launched; their renewal is refused.
#[tokio::test]
async fn queued_siblings_do_not_launch_into_a_failed_workflow() {
    let f = fixture();
    let gate = Arc::new(tokio::sync::Semaphore::new(0));
    *f.dispatcher.gate.lock().unwrap() = Some(gate.clone());
    let (cancel, handle) = f.spawn();
    let wf = f.create(
        true,
        "Doomed",
        json!({ "stages": [{ "key": "s", "tasks": [
            { "key": "a", "prompt": "a" },
            { "key": "b", "prompt": "b" },
        ]}]}),
    );
    eventually("a launching", || f.dispatched() == ["s.a"]).await;
    let before = f.workflow(&wf);
    let mut failed = before.clone();
    failed.status = WorkflowStatus::Failed;
    failed.stages[0].status = WorkflowStageStatus::Failed;
    failed.stages[0].error = Some("failed elsewhere".into());
    let repo = WorkflowRepository::new(f.db.clone());
    assert!(repo.save_progress(&before, &failed).unwrap());

    gate.add_permits(10);
    eventually("a settled", || {
        f.task(&wf, 0, "a").status != WorkflowTaskStatus::Claimed
    })
    .await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(f.dispatched(), ["s.a"], "b launched into a failed workflow");
    stop(cancel, handle).await;
}

/// Round 3 item 3: a wake-up that arrives while the driver holds everything is
/// kept and requeued when the hold clears, even for a workflow the rescan (200
/// newest) no longer lists.
#[tokio::test(start_paused = true)]
async fn wake_ups_deferred_by_a_hold_are_requeued_when_it_clears() {
    let f = fixture();
    let broken = f.create(
        true,
        "Broken",
        json!({ "stages": [{ "key": "b", "tasks": [{ "key": "bad", "prompt": "b" }] }] }),
    );
    f.driver
        .workflows
        .advance(&broken, &f.driver.bindings)
        .unwrap()
        .unwrap();
    f.db.connection()
        .unwrap()
        .execute(
            "UPDATE workflow_tasks SET claim_generation = 'garbled' WHERE task_key = 'bad'",
            [],
        )
        .unwrap();
    // 200 newer active workflows (without parents: they fail as orphans once
    // advanced) push the waiting one out of the rescan.
    for index in 0..200 {
        f.driver
            .workflows
            .create(
                serde_json::from_value(json!({"workflowId": format!("filler-{index:03}"),
                    "stages": [{ "key": "s", "tasks": [{ "key": "t", "prompt": "t" }] }]}))
                .unwrap(),
            )
            .unwrap();
    }
    let (cancel, handle) = f.spawn();
    tokio::time::sleep(Duration::from_secs(1)).await;
    let wf = f.create(
        true,
        "Woken while held",
        json!({ "stages": [{ "key": "s", "tasks": [{ "key": "x", "prompt": "x" }] }] }),
    );
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(f.dispatched().is_empty(), "{:?}", f.dispatched());
    f.db.connection()
        .unwrap()
        .execute_batch(&format!(
            "UPDATE workflows SET updated_at = '2000-01-01T00:00:00+00:00' WHERE id = '{wf}';
             UPDATE workflow_tasks SET claim_generation = 1 WHERE task_key = 'bad';"
        ))
        .unwrap();

    tokio::time::sleep(Duration::from_secs(59)).await; // first tick at t = 60 s
    eventually("deferred wake-up served", || {
        f.dispatched().contains(&"s.x".to_string())
    })
    .await;
    stop(cancel, handle).await;
}

/// Round 4 item 3: a pass that fails (here a transient claim error, fully
/// unwound, nothing persisted) is retried on the next tick, even for a workflow
/// the rescan of the 200 newest no longer lists.
#[tokio::test(start_paused = true)]
async fn a_failed_pass_is_retried_on_the_next_tick() {
    let f = fixture();
    let wf = f.create(
        true,
        "Old",
        json!({ "stages": [{ "key": "s", "tasks": [{ "key": "x", "prompt": "x" }] }] }),
    );
    // Stage already running and the task back to pending: the next pass saves
    // nothing, so a failure there leaves updated_at untouched.
    let job = f
        .driver
        .workflows
        .advance(&wf, &f.driver.bindings)
        .unwrap()
        .unwrap()
        .jobs
        .remove(0);
    WorkflowRepository::new(f.db.clone())
        .settle_claim(
            &wf,
            0,
            "x",
            job.claim_generation,
            WorkflowTaskStatus::Pending,
            None,
            None,
        )
        .unwrap();
    // 200 newer workflows that stay active (waiting for approval).
    for index in 0..200 {
        f.create(
            true,
            &format!("filler {index}"),
            json!({ "stages": [{ "key": "g", "requiresApproval": true,
                "tasks": [{ "key": "t", "prompt": "t" }] }] }),
        );
    }
    f.db.connection()
        .unwrap()
        .execute_batch(&format!(
            "UPDATE workflows SET updated_at = '2000-01-01T00:00:00+00:00' WHERE id = '{wf}';
             CREATE TRIGGER no_claim BEFORE UPDATE ON workflow_tasks
             WHEN OLD.workflow_id = '{wf}' AND NEW.status = 'claimed'
             BEGIN SELECT RAISE(ABORT, 'transient'); END;"
        ))
        .unwrap();
    let (cancel, handle) = f.spawn();
    tokio::time::sleep(Duration::from_secs(1)).await;
    f.driver.workflows.wake(&wf);
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(f.task(&wf, 0, "x").status, WorkflowTaskStatus::Pending);
    assert!(f.dispatched().is_empty(), "{:?}", f.dispatched());
    f.db.connection()
        .unwrap()
        .execute_batch("DROP TRIGGER no_claim;")
        .unwrap();

    tokio::time::sleep(Duration::from_secs(58)).await; // first tick at t = 60 s
    eventually("retried after the tick", || f.dispatched() == ["s.x"]).await;
    stop(cancel, handle).await;
}

/// S4 (docs/123 §5.6): with `leaseEnforce` on, the driver neither recovers nor
/// advances (not even a progress save) until this process holds the lease; the
/// first safety tick after it is acquired runs the startup recovery (`Shared`)
/// and dispatches.
#[tokio::test(start_paused = true)]
async fn an_enforcing_driver_waits_for_the_lease() {
    use crate::models::orchestration_lease::{
        AcquireOutcome, LeaseOwner, LeaseOwnerKind, ORCHESTRATOR_PROTOCOL,
    };
    let f = fixture();
    let lease = Arc::new(crate::services::LeaseService::new(
        crate::repository::LeaseRepository::new(f.db.clone()),
        LeaseOwner {
            id: "host".into(),
            kind: LeaseOwnerKind::Desktop,
            pid: 1,
            started_at: 0,
            protocol: ORCHESTRATOR_PROTOCOL,
        },
    ));
    f.driver
        .workflows
        .set_lease(Some(crate::services::WorkflowLease {
            service: lease.clone(),
            enforce: true,
            startup: crate::services::LeaseStartup::SingleInstance,
        }));
    let (cancel, handle) = f.spawn();
    let wf = f.create(
        false,
        "wf",
        json!({ "stages": [{ "key": "s", "tasks": [{ "key": "x", "prompt": "x" }] }] }),
    );
    // Wake-up delivered and a safety tick passes: nothing moves without the lease.
    tokio::time::sleep(SAFETY_TICK + Duration::from_secs(1)).await;
    assert!(f.dispatched().is_empty());
    assert_ne!(
        f.workflow(&wf).stages[0].status,
        WorkflowStageStatus::Running
    );
    assert_eq!(f.task(&wf, 0, "x").status, WorkflowTaskStatus::Pending);

    assert!(matches!(
        lease.acquire().unwrap(),
        AcquireOutcome::Acquired(_)
    ));
    tokio::time::sleep(SAFETY_TICK).await;
    eventually("dispatch after the lease is held", || {
        f.dispatched() == ["s.x"]
    })
    .await;
    let job = f.dispatcher.jobs.lock().unwrap()[0].clone();
    assert_eq!(job.lease_epoch, Some(1));
    stop(cancel, handle).await;
}

/// S8b-4 (docs/123 §8.4): an enforcing driver waiting for the lease starts as
/// soon as the S1 heartbeat acquires it — a kick, not the next safety tick.
#[tokio::test(start_paused = true)]
async fn first_acquire_kicks_the_driver() {
    use crate::models::orchestration_lease::{
        AcquireOutcome, LeaseOwner, LeaseOwnerKind, ORCHESTRATOR_PROTOCOL,
    };
    let f = fixture();
    let owner = |id: &str| LeaseOwner {
        id: id.into(),
        kind: LeaseOwnerKind::Desktop,
        pid: 1,
        started_at: 0,
        protocol: ORCHESTRATOR_PROTOCOL,
    };
    let repo = crate::repository::LeaseRepository::new(f.db.clone());
    let other = crate::services::LeaseService::new(repo.clone(), owner("other"));
    assert!(matches!(
        other.acquire().unwrap(),
        AcquireOutcome::Acquired(_)
    ));
    let lease = Arc::new(crate::services::LeaseService::new(repo, owner("host")));
    f.driver
        .workflows
        .set_lease(Some(crate::services::WorkflowLease {
            service: lease.clone(),
            enforce: true,
            startup: crate::services::LeaseStartup::SingleInstance,
        }));
    let period = Duration::from_secs(5);
    let mut heartbeat = crate::services::LeaseHeartbeat::spawn_every(lease.clone(), true, period);
    heartbeat.first_attempt().await;
    assert_eq!(lease.fence(), None, "held by the other process");
    let (cancel, handle) = f.spawn();
    let _wf = f.create(
        false,
        "wf",
        json!({ "stages": [{ "key": "s", "tasks": [{ "key": "x", "prompt": "x" }] }] }),
    );
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(f.dispatched().is_empty());

    // The other process lets go; the heartbeat acquires at t = 5 s. The driver
    // must start right then, far before its first safety tick (t = 60 s).
    assert!(other.release_unclean().unwrap());
    let started = tokio::time::Instant::now();
    eventually("dispatch right after the acquire", || {
        f.dispatched() == ["s.x"]
    })
    .await;
    assert!(lease.fence().is_some());
    assert!(
        started.elapsed() < SAFETY_TICK / 2,
        "{:?}",
        started.elapsed()
    );
    stop(cancel, handle).await;
    assert!(heartbeat.stop_and_release_unclean().await.unwrap());
}

/// S8b-4: only an enforcing lease kicks the driver on acquire. Without
/// `leaseEnforce` (the desktop default) the driver never waits for the lease, and
/// a kick would add a recovery pass that did not happen before.
#[tokio::test(start_paused = true)]
async fn only_an_enforcing_lease_kicks_the_driver() {
    use crate::models::orchestration_lease::{LeaseOwner, LeaseOwnerKind, ORCHESTRATOR_PROTOCOL};
    use futures_util::FutureExt;
    for enforce in [false, true] {
        let f = fixture();
        let lease = Arc::new(crate::services::LeaseService::new(
            crate::repository::LeaseRepository::new(f.db.clone()),
            LeaseOwner {
                id: "host".into(),
                kind: LeaseOwnerKind::Desktop,
                pid: 1,
                started_at: 0,
                protocol: ORCHESTRATOR_PROTOCOL,
            },
        ));
        f.driver
            .workflows
            .set_lease(Some(crate::services::WorkflowLease {
                service: lease.clone(),
                enforce,
                startup: crate::services::LeaseStartup::SingleInstance,
            }));
        let mut heartbeat =
            crate::services::LeaseHeartbeat::spawn_every(lease.clone(), enforce, SAFETY_TICK);
        heartbeat.first_attempt().await;
        assert!(lease.fence().is_some());
        assert_eq!(
            f.driver.workflows.kicked().now_or_never().is_some(),
            enforce,
            "enforce={enforce}"
        );
        assert!(heartbeat.stop_and_release_unclean().await.unwrap());
    }
}
