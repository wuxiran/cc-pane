use super::*;

#[test]
fn progress_stages_report_activity() {
    let mut progress = InstallProgress {
        model_id: "sense-voice".into(),
        stage: "model",
        received: 1,
        total: 2,
        error: None,
    };
    assert!(progress.active());
    progress.stage = "done";
    assert!(!progress.active());
    progress.stage = "error";
    assert!(!progress.active());
}

#[test]
fn cancel_without_job_is_noop() {
    reset_for_test();
    cancel();
    assert!(current_progress().is_none());
}
