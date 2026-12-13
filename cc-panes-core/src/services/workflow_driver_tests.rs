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
    jobs: Mutex<Vec<DispatchJob>>,
    /// task key → failure reason.
    failures: Mutex<HashMap<String, String>>,
}

impl WorkflowDispatcher for FakeDispatcher {
    fn dispatch<'a>(&'a self, job: &'a DispatchJob) -> DispatchFuture<'a> {
        Box::pin(async move {
            self.jobs.lock().unwrap().push(job.clone());
            if let Some(reason) = self.failures.lock().unwrap().get(&job.task_key) {
                return Err(reason.clone());
            }
            let child = child_binding(
                &self.bindings,
                &job.workflow_id,
                &format!("{} · {}", job.stage_key, job.task_key),
                Some(job.receipt_metadata()),
            );
            let child = self
                .bindings
                .update(
                    &child.id,
                    UpdateTaskBindingRequest {
                        session_id: Some(format!("pty-{}", job.task_key)),
                        status: Some(TaskBindingStatus::Running),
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
        jobs: Mutex::default(),
        failures: Mutex::default(),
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

    /// Backdate every claimed task as if it had been claimed `minutes` ago.
    fn age_claims(&self, minutes: i64) {
        let at = (chrono::Utc::now() - chrono::Duration::minutes(minutes)).to_rfc3339();
        self.db
            .connection()
            .unwrap()
            .execute(
                "UPDATE workflow_tasks SET updated_at = ?1 WHERE status = 'claimed'",
                [at],
            )
            .unwrap();
    }

    /// Wire wakers like the desktop's spawn_workflow_driver and start the loop.
    fn spawn(
        &self,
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
        let handle = tokio::spawn(run_driver(self.driver.clone(), rx, cancel_rx));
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

#[tokio::test]
async fn dispatch_failure_fails_task_then_workflow_and_owned_parent() {
    let f = fixture();
    f.fail_dispatch("bad", "no runtime");
    let wf = f.create(
        true,
        "Fails",
        json!({ "stages": [
            { "key": "s", "tasks": [{ "key": "bad", "prompt": "x" }] },
            { "key": "t", "tasks": [{ "key": "later", "prompt": "y" }] },
        ]}),
    );
    f.advance(&wf).await;
    let task = f.task(&wf, 0, "bad");
    assert_eq!(task.status, WorkflowTaskStatus::Failed);
    assert_eq!(task.error.as_deref(), Some("no runtime"));
    assert!(task.binding_id.is_none());
    assert!(f.children(&wf).is_empty());
    // Folded into the stage on the next (woken) pass.
    assert_eq!(f.workflow(&wf).status, WorkflowStatus::Running);
    assert_eq!(f.events(), [changed(&wf)]);

    f.advance(&wf).await;
    let workflow = f.workflow(&wf);
    assert_eq!(workflow.status, WorkflowStatus::Failed);
    assert_eq!(
        workflow.stages[0].error.as_deref(),
        Some("task 'bad' failed: no runtime")
    );
    assert_eq!(f.dispatched(), ["s.bad"], "later stages never start");
    let parent = f.binding(&wf);
    assert_eq!(parent.status, TaskBindingStatus::Failed);
    assert_eq!(
        parent.completion_summary.as_deref(),
        Some("task 'bad' failed: no runtime")
    );
    assert_eq!(f.events().len(), 2);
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

    // The crash was long ago: every claim is past the age guard.
    f.age_claims(11);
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
    f.age_claims(11);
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

/// Age guard: a claim younger than STALE_CLAIM_AGE at startup may belong to a driver
/// that is still dispatching it, so it is left alone; the safety tick recovers it
/// once it has aged.
#[tokio::test(start_paused = true)]
async fn fresh_claims_are_recovered_on_a_later_safety_tick() {
    let f = fixture();
    let wf = f.create(
        true,
        "Fresh",
        json!({ "stages": [{ "key": "s", "tasks": [{ "key": "x", "prompt": "x" }] }] }),
    );
    f.driver
        .workflows
        .advance(&wf, &f.driver.bindings)
        .unwrap()
        .unwrap();
    let (cancel, handle) = f.spawn();

    // Startup and a tick later: still claimed, never dispatched.
    tokio::time::sleep(SAFETY_TICK + Duration::from_secs(1)).await;
    assert_eq!(f.task(&wf, 0, "x").status, WorkflowTaskStatus::Claimed);
    assert!(f.dispatched().is_empty());

    // Once the claim is stale the next tick releases it and the driver dispatches it.
    f.age_claims(11);
    tokio::time::sleep(SAFETY_TICK).await;
    eventually("stale claim re-dispatched", || {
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
    let handle = tokio::spawn(run_driver(f.driver.clone(), rx, cancel_rx));
    drop(tx);
    tokio::time::timeout(Duration::from_secs(5), handle)
        .await
        .expect("driver stops when every waker is gone")
        .unwrap();
}
