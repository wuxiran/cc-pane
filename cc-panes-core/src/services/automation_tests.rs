use super::*;

fn def(enabled: bool, next_run_at: Option<i64>, grace_minutes: u32) -> AutomationDef {
    AutomationDef {
        id: "a".into(),
        name: "n".into(),
        prompt: "p".into(),
        cwd: ".".into(),
        workspace_name: None,
        engine_id: "claude".into(),
        schedule: "0 9 * * *".into(),
        enabled,
        grace_minutes,
        timeout_minutes: 30,
        auto_approve: true,
        created_at: 0,
        updated_at: 0,
        next_run_at,
    }
}

#[test]
fn plan_tick_waits_until_due() {
    assert_eq!(
        plan_tick(&def(true, Some(1_000), 10), 999),
        TickAction::Wait
    );
    assert_eq!(
        plan_tick(&def(false, Some(1_000), 10), 2_000),
        TickAction::Wait
    );
    assert_eq!(plan_tick(&def(true, None, 10), 2_000), TickAction::Wait);
}

#[test]
fn plan_tick_dispatches_within_grace() {
    let action = plan_tick(&def(true, Some(1_000), 10), 1_000 + 9 * 60_000);
    assert_eq!(
        action,
        TickAction::Dispatch {
            scheduled_for: 1_000
        }
    );
}

#[test]
fn plan_tick_skips_beyond_grace() {
    let action = plan_tick(&def(true, Some(1_000), 10), 1_000 + 11 * 60_000);
    assert_eq!(
        action,
        TickAction::SkipMissed {
            scheduled_for: 1_000
        }
    );
}

#[test]
fn next_occurrence_parses_five_field_cron() {
    let now = Local::now();
    let next = next_occurrence_millis("*/5 * * * *", now).expect("next occurrence");
    assert!(next > now.timestamp_millis());
    assert!(next <= now.timestamp_millis() + 5 * 60_000 + 1_000);
}

#[test]
fn next_occurrence_rejects_garbage() {
    assert!(next_occurrence_millis("not a cron", Local::now()).is_err());
}

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

#[derive(Default)]
struct Engine {
    started: AtomicUsize,
    stopped: AtomicUsize,
    blocked: AtomicBool,
}

impl AutomationEngine for Engine {
    fn validate(&self, _: &str) -> AppResult<()> {
        Ok(())
    }

    fn execute<'a>(&'a self, _: &'a str, _: &'a AutomationDef) -> BoxFuture<'a, AppResult<String>> {
        Box::pin(async move {
            self.started.fetch_add(1, Ordering::SeqCst);
            if self.blocked.load(Ordering::SeqCst) {
                std::future::pending::<()>().await;
            }
            Ok("end_turn".into())
        })
    }

    fn stop<'a>(&'a self, _: &'a str) -> BoxFuture<'a, AppResult<()>> {
        self.stopped.fetch_add(1, Ordering::SeqCst);
        Box::pin(async { Ok(()) })
    }
}

fn service(path: &Path, engine: &Arc<Engine>) -> Arc<AutomationService> {
    Arc::new(AutomationService::new(
        path.to_owned(),
        Handle::current(),
        engine.clone(),
        Arc::new(crate::events::NoopEmitter),
        || Ok(Box::new(())),
    ))
}

async fn until(condition: impl Fn() -> bool) {
    tokio::time::timeout(Duration::from_secs(5), async {
        while !condition() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("automation reached expected state");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_schedulers_consume_one_due_occurrence_and_ignore_stale_scans() {
    let tmp = tempfile::tempdir().unwrap();
    let engine = Arc::new(Engine::default());
    let a = service(tmp.path(), &engine);
    let b = service(tmp.path(), &engine);
    let scheduled = unix_millis() - 5000;
    a.write_def(&def(true, Some(scheduled), 10)).unwrap();
    let start = Arc::new(std::sync::Barrier::new(2));
    let compete = |svc: Arc<AutomationService>| {
        let start = start.clone();
        tokio::task::spawn_blocking(move || {
            start.wait();
            svc.dispatch("a", None).unwrap();
        })
    };
    let (first, second) = tokio::join!(compete(a.clone()), compete(b.clone()));
    first.unwrap();
    second.unwrap();
    until(|| !a.runs("a").is_empty()).await;
    assert_eq!(a.runs("a").len(), 1);
    assert_eq!(a.runs("a")[0].scheduled_for, scheduled);
    assert_eq!(engine.started.load(Ordering::SeqCst), 1);
    assert!(a.get("a").unwrap().next_run_at.unwrap() > scheduled);
    a.write_def(&def(false, Some(scheduled), 10)).unwrap();
    b.dispatch("a", None).unwrap();
    assert_eq!(engine.started.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn handover_stops_the_adapter_and_preserves_cross_host_overlap_exclusion() {
    let tmp = tempfile::tempdir().unwrap();
    let engine = Arc::new(Engine::default());
    engine.blocked.store(true, Ordering::SeqCst);
    let a = service(tmp.path(), &engine);
    let b = service(tmp.path(), &engine);
    a.write_def(&def(false, None, 10)).unwrap();
    a.run_now("a").await.unwrap();
    until(|| engine.started.load(Ordering::SeqCst) == 1).await;
    b.run_now("a").await.unwrap();
    assert_eq!(b.runs("a")[0].status, "skipped_overlap");
    a.shutdown();
    until(|| b.runs("a").len() == 2).await;
    assert_eq!(b.runs("a")[0].status, "failed");
    assert_eq!(engine.stopped.load(Ordering::SeqCst), 1);
    assert!(a.run_now("a").await.is_err());
    engine.blocked.store(false, Ordering::SeqCst);
    b.run_now("a").await.unwrap();
    until(|| b.runs("a").len() == 3).await;
    assert_eq!(b.runs("a")[0].status, "completed");
    assert_eq!(engine.started.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn rejected_admission_does_not_advance_the_schedule_or_start_a_run() {
    let tmp = tempfile::tempdir().unwrap();
    let engine = Arc::new(Engine::default());
    let mut scheduler = service(tmp.path(), &engine);
    Arc::get_mut(&mut scheduler).unwrap().admit = Arc::new(|| Err("lease lost".into()));
    let scheduled = unix_millis() - 5000;
    scheduler
        .write_def(&def(true, Some(scheduled), 10))
        .unwrap();
    scheduler.tick();
    assert!(scheduler.run_now("a").await.is_err());
    assert_eq!(scheduler.get("a").unwrap().next_run_at, Some(scheduled));
    assert_eq!(engine.started.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn desktop_yields_only_to_a_live_automation_host() {
    let tmp = tempfile::tempdir().unwrap();
    let engine = Arc::new(Engine::default());
    let mut service = service(tmp.path(), &engine);
    Arc::get_mut(&mut service).unwrap().desktop = Some(tmp.path().to_owned());
    let mut value = json!({"pid":std::process::id(), "lifecycle":"ready",
    "bridge":{"token":"bridge"}, "mcpServers":{"ccpanes":{
        "url":"http://127.0.0.1:31824/mcp", "headers":{"Authorization":"Bearer test"}
    }}});
    let manifest = tmp
        .path()
        .join(orchestrator_manifest::ORCHESTRATOR_MANIFEST_FILE);
    let save = |m: &serde_json::Value| std::fs::write(&manifest, m.to_string()).unwrap();
    save(&value);
    assert!(
        service.admit("codex").is_ok(),
        "old daemon leaves scheduling local"
    );
    value[AUTOMATION_HOST_FIELD] = json!("daemon");
    save(&value);
    assert!(service.admit("codex").is_err());
    assert!(
        service.admit("dsh").is_ok() && service.admit("claude").is_ok(),
        "desktop-only engine stays local"
    );
    value["lifecycle"] = json!("stopped");
    save(&value);
    assert!(service.admit("codex").is_ok());
}

#[tokio::test]
async fn handover_before_first_poll_restores_only_the_unstarted_occurrence() {
    let tmp = tempfile::tempdir().unwrap();
    let engine = Arc::new(Engine::default());
    let mut scheduler = service(tmp.path(), &engine);
    let checks = AtomicUsize::new(0);
    Arc::get_mut(&mut scheduler).unwrap().admit = Arc::new(move || {
        if checks.fetch_add(1, Ordering::SeqCst).is_multiple_of(2) {
            Ok(Box::new(()))
        } else {
            Err("handover".into())
        }
    });
    let scheduled = unix_millis() - 5000;
    scheduler
        .write_def(&def(true, Some(scheduled), 10))
        .unwrap();
    scheduler.tick();
    until(|| scheduler.get("a").unwrap().next_run_at == Some(scheduled)).await;
    assert!(scheduler.run_now("a").await.is_err());
    assert_eq!(engine.started.load(Ordering::SeqCst), 0);
    assert!(scheduler.runs("a").is_empty());
    let claimed = def(true, Some(scheduled + 50000), 10);
    scheduler.write_def(&claimed).unwrap();
    scheduler.set_enabled("a", false).unwrap();
    scheduler.restore_unstarted(&claimed, scheduled).unwrap();
    assert!(!scheduler.get("a").unwrap().enabled);
}
