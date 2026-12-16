use super::*;

fn plan(setup: &[&str], always_allowed: bool) -> WorktreeSetupPlan {
    WorktreeSetupPlan {
        project_path: "/repo".into(),
        worktree_path: "/repo-worktrees/a".into(),
        setup: setup.iter().map(|item| item.to_string()).collect(),
        command_line: setup.join(" && "),
        config_hash: "h".into(),
        always_allowed,
        copied_files: vec![],
        sparse_applied: false,
        warnings: vec![],
    }
}

#[test]
fn only_always_allowed_setup_runs_on_dispatch() {
    assert_eq!(dispatch_setup_decision(None), DispatchSetupDecision::None);
    assert_eq!(
        dispatch_setup_decision(Some(&plan(&[], true))),
        DispatchSetupDecision::None
    );
    assert_eq!(
        dispatch_setup_decision(Some(&plan(&["npm ci"], false))),
        DispatchSetupDecision::NotApproved
    );
    assert_eq!(
        dispatch_setup_decision(Some(&plan(&["npm ci", "make"], true))),
        DispatchSetupDecision::Run("npm ci && make".into())
    );
}

#[test]
fn skipped_setup_explains_itself() {
    let pending = plan(&["npm ci"], false);
    let summary = setup_summary(Some(&pending), &DispatchSetupDecision::NotApproved, None);
    assert_eq!(summary["status"], "skipped");
    assert!(summary["note"].as_str().unwrap().contains("始终允许"));
    let failed = setup_summary(None, &DispatchSetupDecision::None, Some("boom"));
    assert_eq!(failed["status"], "error");
}
