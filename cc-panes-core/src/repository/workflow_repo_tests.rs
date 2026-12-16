use super::*;
use crate::services::workflow_engine::initial_workflow;

fn repo() -> WorkflowRepository {
    WorkflowRepository::new(Arc::new(Database::new_in_memory().unwrap()))
}

fn sample() -> Workflow {
    let request: CreateWorkflowRequest = serde_json::from_value(serde_json::json!({
        "workflowId": "wf",
        "pools": {"codex": 2},
        "stages": [
            {"key": "plan", "tasks": [{"key": "a", "prompt": "p", "resultSchema": {"type": "object"}}]},
            {"key": "impl", "requiresApproval": true,
             "tasks": [{"key": "z", "prompt": "z"}, {"key": "b", "prompt": "b", "cliTool": "codex"}]}
        ]
    }))
    .unwrap();
    initial_workflow(&request, "t0")
}

/// The sample with stage 0 running, as the reducer leaves it before claiming.
fn started(repo: &WorkflowRepository) -> Workflow {
    let fresh = sample();
    repo.insert(&fresh).unwrap();
    let mut running = fresh.clone();
    running.stages[0].status = WorkflowStageStatus::Running;
    assert!(repo.save_progress(&fresh, &running).unwrap());
    repo.get("wf").unwrap().unwrap()
}

/// Round 3 item 4: claims and renewals need a live workflow and a running
/// stage, checked in the same statement.
#[test]
fn claims_and_renewals_require_a_live_workflow_and_running_stage() {
    let repo = repo();
    let fresh = sample();
    repo.insert(&fresh).unwrap();
    assert!(
        repo.claim_task("wf", 0, "a").unwrap().is_none(),
        "stage not running yet"
    );
    let mut started = fresh.clone();
    started.stages[0].status = WorkflowStageStatus::Running;
    assert!(repo.save_progress(&fresh, &started).unwrap());
    let generation = repo.claim_task("wf", 0, "a").unwrap().unwrap();
    let mut failed = started.clone();
    failed.status = WorkflowStatus::Failed;
    assert!(repo.save_progress(&started, &failed).unwrap());
    assert!(
        repo.refresh_claim("wf", 0, "a", generation)
            .unwrap()
            .is_none(),
        "renewed a claim in a failed workflow"
    );

    let repo = WorkflowRepository::new(Arc::new(Database::new_in_memory().unwrap()));
    let started = {
        repo.insert(&fresh).unwrap();
        let mut running = fresh.clone();
        running.stages[0].status = WorkflowStageStatus::Running;
        repo.save_progress(&fresh, &running).unwrap();
        running
    };
    let generation = repo.claim_task("wf", 0, "a").unwrap().unwrap();
    let mut stage_failed = started.clone();
    stage_failed.stages[0].status = WorkflowStageStatus::Failed;
    assert!(repo.save_progress(&started, &stage_failed).unwrap());
    assert!(
        repo.refresh_claim("wf", 0, "a", generation)
            .unwrap()
            .is_none(),
        "renewed a claim in a failed stage"
    );
    assert!(repo.claim_task("wf", 1, "z").unwrap().is_none());
}

/// Round 3 item 1: the receipt binding is write-once per claim and only for
/// the claim's holder.
#[test]
fn bind_receipt_is_write_once_for_the_holder() {
    let repo = repo();
    started(&repo);
    let generation = repo.claim_task("wf", 0, "a").unwrap().unwrap();
    assert!(!repo
        .bind_receipt("wf", 0, "a", generation + 1, "x")
        .unwrap());
    assert!(repo
        .bind_receipt("wf", 0, "a", generation, "child")
        .unwrap());
    assert!(repo
        .bind_receipt("wf", 0, "a", generation, "child")
        .unwrap());
    assert!(!repo
        .bind_receipt("wf", 0, "a", generation, "other")
        .unwrap());
    assert_eq!(
        claim_of(&repo, "a").unwrap().receipt_binding_id.as_deref(),
        Some("child")
    );
}

/// Round 3 item 3: an approval also bumps the workflow's updated_at, so the
/// driver's rescan (newest first) keeps it in view.
#[test]
fn approval_bumps_the_workflow_timestamp() {
    let repo = repo();
    let fresh = sample();
    repo.insert(&fresh).unwrap();
    let mut waiting = fresh.clone();
    waiting.stages[1].status = WorkflowStageStatus::WaitingApproval;
    repo.save_progress(&fresh, &waiting).unwrap();
    repo.db
        .connection()
        .unwrap()
        .execute(
            "UPDATE workflows SET updated_at = '2000-01-01T00:00:00Z'",
            [],
        )
        .unwrap();
    assert!(repo.approve("wf", 1, "t1", "desktop").unwrap());
    assert_ne!(
        repo.get("wf").unwrap().unwrap().updated_at,
        "2000-01-01T00:00:00Z"
    );
}

#[test]
fn round_trips_and_rejects_duplicates() {
    let repo = repo();
    let workflow = sample();
    repo.insert(&workflow).unwrap();
    let loaded = repo.get("wf").unwrap().unwrap();
    assert_eq!(loaded.stages, workflow.stages);
    assert_eq!(loaded.pools.get("codex"), Some(&2));
    // Declaration order survives even when keys are not sorted.
    assert_eq!(loaded.stages[1].tasks[0].key, "z");
    assert!(repo
        .insert(&workflow)
        .unwrap_err()
        .contains("already exists"));
    assert!(repo.get("missing").unwrap().is_none());
}

#[test]
fn claim_is_compare_and_set() {
    let repo = repo();
    started(&repo);
    let generation = repo.claim_task("wf", 0, "a").unwrap().expect("claimed");
    assert_eq!(generation, 1);
    assert!(
        repo.claim_task("wf", 0, "a").unwrap().is_none(),
        "second claim must lose"
    );
    let running = WorkflowTaskStatus::Running;
    assert!(repo
        .settle_claim("wf", 0, "a", generation, running, Some("child"), None)
        .unwrap());
    let failed = WorkflowTaskStatus::Failed;
    assert!(!repo
        .settle_claim("wf", 0, "a", generation, failed, None, Some("late"))
        .unwrap());
    let task = &repo.get("wf").unwrap().unwrap().stages[0].tasks[0];
    assert_eq!(task.status, WorkflowTaskStatus::Running);
    assert_eq!(task.binding_id.as_deref(), Some("child"));
}

fn claim_of(repo: &WorkflowRepository, key: &str) -> Option<ClaimedTask> {
    repo.claimed_tasks()
        .unwrap()
        .into_iter()
        .find(|claim| claim.task_key == key)
}

fn task_of(repo: &WorkflowRepository, stage: usize, key: &str) -> WorkflowTask {
    repo.get("wf").unwrap().unwrap().stages[stage]
        .tasks
        .iter()
        .find(|task| task.key == key)
        .unwrap()
        .clone()
}

fn updated_at(repo: &WorkflowRepository, key: &str) -> String {
    repo.db
        .connection()
        .unwrap()
        .query_row(
            "SELECT updated_at FROM workflow_tasks WHERE task_key = ?1",
            [key],
            |row| row.get(0),
        )
        .unwrap()
}

/// Two drivers on one database (Codex repro, docs/121 3.1b item 3): driver A
/// claims, driver B's recovery releases the claim as stale and B claims again.
/// A's late settle and renewal must miss B's claim; so must a recovery pass
/// that read the old generation.
#[test]
fn two_driver_race_cannot_settle_a_newer_claim() {
    let repo = repo();
    started(&repo);
    let (pending, running) = (WorkflowTaskStatus::Pending, WorkflowTaskStatus::Running);
    let gen_a = repo.claim_task("wf", 0, "a").unwrap().expect("A claims");
    // B's recovery read the claim (generation A) and releases it.
    assert_eq!(claim_of(&repo, "a").unwrap().generation, gen_a);
    assert!(repo
        .settle_claim("wf", 0, "a", gen_a, pending, None, None)
        .unwrap());
    let gen_b = repo.claim_task("wf", 0, "a").unwrap().expect("B claims");
    assert_eq!(gen_b, gen_a + 1);

    // A's dispatch finishes late; a second B recovery pass replays the old read.
    assert!(repo.refresh_claim("wf", 0, "a", gen_a).unwrap().is_none());
    assert!(!repo.rearm_claim("wf", 0, "a", gen_a).unwrap());
    assert!(!repo
        .settle_claim("wf", 0, "a", gen_a, running, Some("dup"), None)
        .unwrap());
    assert!(!repo
        .settle_claim("wf", 0, "a", gen_a, pending, None, None)
        .unwrap());
    assert_eq!(claim_of(&repo, "a").unwrap().generation, gen_b);

    let renewed = repo
        .refresh_claim("wf", 0, "a", gen_b)
        .unwrap()
        .expect("B renews");
    assert_eq!(renewed, gen_b + 1);
    assert!(
        !repo
            .settle_claim("wf", 0, "a", gen_b, running, Some("b"), None)
            .unwrap(),
        "renewal retires the old generation"
    );
    assert!(repo
        .settle_claim("wf", 0, "a", renewed, running, Some("b"), None)
        .unwrap());
    let task = task_of(&repo, 0, "a");
    assert_eq!(task.status, WorkflowTaskStatus::Running);
    assert_eq!(task.binding_id.as_deref(), Some("b"));
}

fn claimed_recently(repo: &WorkflowRepository, key: &str) -> bool {
    let claimed_at = claim_of(repo, key).unwrap().claimed_at.unwrap();
    let claimed_at = chrono::DateTime::parse_from_rfc3339(&claimed_at).unwrap();
    (chrono::Utc::now() - claimed_at.with_timezone(&chrono::Utc))
        .num_seconds()
        .abs()
        < 60
}

fn set_claimed_at(repo: &WorkflowRepository, at: &str) {
    repo.db
        .connection()
        .unwrap()
        .execute("UPDATE workflow_tasks SET claimed_at = ?1", [at])
        .unwrap();
}

/// Renewal restarts the claim clock with a new generation; rearming restarts
/// it but keeps the holder's generation.
#[test]
fn renew_and_rearm_reset_claimed_at() {
    let repo = repo();
    started(&repo);
    let generation = repo.claim_task("wf", 0, "a").unwrap().unwrap();
    assert!(claimed_recently(&repo, "a"));
    set_claimed_at(&repo, "2000-01-01T00:00:00Z");
    let renewed = repo
        .refresh_claim("wf", 0, "a", generation)
        .unwrap()
        .unwrap();
    assert!(claimed_recently(&repo, "a"), "renewal keeps the old clock");
    set_claimed_at(&repo, "2999-01-01T00:00:00Z");
    assert!(repo.rearm_claim("wf", 0, "a", renewed).unwrap());
    assert_eq!(claim_of(&repo, "a").unwrap().generation, renewed);
    assert!(claimed_recently(&repo, "a"), "rearm keeps the future clock");
}

#[test]
fn rearm_resets_claimed_at_and_keeps_the_generation() {
    let repo = repo();
    started(&repo);
    let generation = repo.claim_task("wf", 0, "a").unwrap().unwrap();
    repo.db
        .connection()
        .unwrap()
        .execute(
            "UPDATE workflow_tasks SET claimed_at = '2999-01-01T00:00:00Z'",
            [],
        )
        .unwrap();
    assert!(repo.rearm_claim("wf", 0, "a", generation).unwrap());
    let claim = claim_of(&repo, "a").unwrap();
    assert_eq!(claim.generation, generation);
    let claimed_at = chrono::DateTime::parse_from_rfc3339(&claim.claimed_at.unwrap()).unwrap();
    let distance = chrono::Utc::now() - claimed_at.with_timezone(&chrono::Utc);
    assert!(distance.num_seconds().abs() < 60);
}

/// Codex repro (round 2, item 1): A and B read the new workflow; A claims and
/// settles 'a' to running; B's stale reduction must neither put 'a' back to
/// pending nor let B claim it again. A stale snapshot holding 'a' as claimed
/// must not resurrect the claim either.
#[test]
fn stale_progress_save_cannot_resurrect_a_settled_task() {
    let repo = repo();
    let fresh = sample();
    repo.insert(&fresh).unwrap();
    let read_by_b = repo.get("wf").unwrap().unwrap();
    let mut by_a = read_by_b.clone();
    by_a.stages[0].status = WorkflowStageStatus::Running;
    assert!(repo.save_progress(&read_by_b, &by_a).unwrap());
    let generation = repo.claim_task("wf", 0, "a").unwrap().unwrap();
    let running = WorkflowTaskStatus::Running;
    assert!(repo
        .settle_claim("wf", 0, "a", generation, running, Some("child-a"), None)
        .unwrap());

    // B's stale reduction of the fresh workflow.
    let mut by_b = read_by_b.clone();
    by_b.stages[0].status = WorkflowStageStatus::Running;
    by_b.stages[0].tasks[0].error = Some("stale".into());
    assert!(!repo.save_progress(&read_by_b, &by_b).unwrap(), "conflict");
    let task = task_of(&repo, 0, "a");
    assert_eq!(task.status, WorkflowTaskStatus::Running);
    assert_eq!(task.binding_id.as_deref(), Some("child-a"));
    assert!(task.error.is_none(), "conflicting save must write nothing");
    assert!(repo.claim_task("wf", 0, "a").unwrap().is_none());

    // A stale snapshot from while 'a' was claimed.
    let mut claimed_view = repo.get("wf").unwrap().unwrap();
    claimed_view.stages[0].tasks[0].status = WorkflowTaskStatus::Claimed;
    claimed_view.stages[0].tasks[0].binding_id = None;
    let mut reduced = claimed_view.clone();
    reduced.stages[1].tasks[0].error = Some("other".into());
    assert!(
        repo.save_progress(&claimed_view, &reduced).unwrap(),
        "the unrelated transition still applies"
    );
    assert_eq!(task_of(&repo, 0, "a").status, WorkflowTaskStatus::Running);
    assert!(claim_of(&repo, "a").is_none());

    // A reducer output that tries to write a claim is refused outright.
    let current = repo.get("wf").unwrap().unwrap();
    let mut forged = current.clone();
    forged.stages[0].tasks[0].status = WorkflowTaskStatus::Claimed;
    assert!(repo.save_progress(&current, &forged).is_err());
    assert_eq!(task_of(&repo, 0, "a").status, WorkflowTaskStatus::Running);
}

/// Each changed row is checked against its own prior state, and a conflict
/// anywhere writes nothing (not even the rows before it).
#[test]
fn every_changed_row_checks_its_own_prior_state() {
    // Task row: another writer finished 'a' (running → done); the stale save
    // wants running → failed, plus earlier workflow and stage changes.
    let repo = repo();
    let fresh = started(&repo);
    let generation = repo.claim_task("wf", 0, "a").unwrap().unwrap();
    let running = WorkflowTaskStatus::Running;
    repo.settle_claim("wf", 0, "a", generation, running, Some("c1"), None)
        .unwrap();
    let read = repo.get("wf").unwrap().unwrap();
    let mut done = read.clone();
    done.stages[0].tasks[0].status = WorkflowTaskStatus::Done;
    assert!(repo.save_progress(&read, &done).unwrap());
    let mut stale = read.clone();
    stale.status = WorkflowStatus::Failed;
    stale.stages[0].error = Some("stale".into());
    stale.stages[0].tasks[0].status = WorkflowTaskStatus::Failed;
    assert!(!repo.save_progress(&read, &stale).unwrap());
    let now = repo.get("wf").unwrap().unwrap();
    assert_eq!(
        now.status,
        WorkflowStatus::Running,
        "partial save committed"
    );
    assert!(now.stages[0].error.is_none(), "partial save committed");
    assert_eq!(now.stages[0].tasks[0].status, WorkflowTaskStatus::Done);

    // Workflow row: another writer failed the workflow; a stale save that
    // only touches a task must not apply.
    let repo = WorkflowRepository::new(Arc::new(Database::new_in_memory().unwrap()));
    repo.insert(&fresh).unwrap();
    let mut failed = fresh.clone();
    failed.status = WorkflowStatus::Failed;
    assert!(repo.save_progress(&fresh, &failed).unwrap());
    let mut stale = fresh.clone();
    stale.stages[1].tasks[0].error = Some("stale".into());
    assert!(!repo.save_progress(&fresh, &stale).unwrap());
    assert!(task_of(&repo, 1, "z").error.is_none());
}

/// Only rows the reducer changed are written; a claimed row and its claim
/// columns are never touched.
#[test]
fn save_progress_skips_claimed_and_unchanged_rows() {
    let repo = repo();
    started(&repo);
    repo.db
        .connection()
        .unwrap()
        .execute("UPDATE workflow_tasks SET updated_at = 'before'", [])
        .unwrap();
    let generation = repo.claim_task("wf", 0, "a").unwrap().unwrap();
    let claim = claim_of(&repo, "a").unwrap();
    let before = repo.get("wf").unwrap().unwrap();
    let mut after = before.clone();
    after.stages[1].tasks[1].error = Some("changed".into());
    assert!(repo.save_progress(&before, &after).unwrap());
    assert_eq!(claim_of(&repo, "a"), Some(claim));
    assert_eq!(claim_of(&repo, "a").unwrap().generation, generation);
    assert_eq!(updated_at(&repo, "z"), "before", "unchanged row touched");
    assert_ne!(updated_at(&repo, "b"), "before", "changed row not saved");
    assert_eq!(task_of(&repo, 1, "b").error.as_deref(), Some("changed"));
}

#[test]
fn approval_survives_progress_saves_and_only_applies_when_waiting() {
    let repo = repo();
    let fresh = sample();
    repo.insert(&fresh).unwrap();
    assert!(
        !repo.approve("wf", 1, "t1", "desktop").unwrap(),
        "not waiting yet"
    );
    let mut waiting = fresh.clone();
    waiting.stages[1].status = WorkflowStageStatus::WaitingApproval;
    assert!(repo.save_progress(&fresh, &waiting).unwrap());
    assert!(repo.approve("wf", 1, "t1", "desktop").unwrap());
    assert!(!repo.approve("wf", 1, "t2", "mcp").unwrap(), "idempotent");
    // A snapshot from before the approval (approved_at = None) must not erase it.
    let mut running = waiting.clone();
    running.stages[1].status = WorkflowStageStatus::Running;
    assert!(repo.save_progress(&waiting, &running).unwrap());
    let stage = &repo.get("wf").unwrap().unwrap().stages[1];
    assert_eq!(stage.approved_at.as_deref(), Some("t1"));
    assert_eq!(stage.approved_via.as_deref(), Some("desktop"));
}

#[test]
fn lists_active_workflows_only_when_asked() {
    let repo = repo();
    let fresh = sample();
    repo.insert(&fresh).unwrap();
    assert_eq!(repo.list(true, 10).unwrap().len(), 1);
    let mut done = fresh.clone();
    done.status = WorkflowStatus::Done;
    done.stages[0].tasks[0].result = Some(serde_json::json!({"x": 1}));
    assert!(repo.save_progress(&fresh, &done).unwrap());
    assert!(repo.list(true, 10).unwrap().is_empty());
    let all = repo.list(false, 10).unwrap();
    assert_eq!(
        all[0].stages[0].tasks[0].result,
        Some(serde_json::json!({"x": 1}))
    );
}
