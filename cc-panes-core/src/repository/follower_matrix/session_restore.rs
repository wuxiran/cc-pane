use super::{desktop_moves_past_window, follower, leader, on_both, Side};
use crate::models::session_restore::{SavedSession, TerminalSessionProvenance};
use crate::repository::SessionRestoreRepository;

fn session(session_id: &str) -> SavedSession {
    SavedSession {
        launch_cwd: None,
        workspace_snapshot_id: None,
        session_id: session_id.into(),
        tab_id: format!("t-{session_id}"),
        pane_id: format!("p-{session_id}"),
        terminal_pane_id: None,
        layout_id: None,
        wsl_config: None,
        machine_name: None,
        observer_instance_id: None,
        daemon_generation: None,
        birth_nonce: None,
        origin_instance_id: None,
        project_path: "/repo".into(),
        workspace_name: None,
        workspace_path: None,
        provider_id: None,
        provider_account_id: None,
        provider_selection: None,
        launch_profile_id: None,
        cli_tool: "claude".into(),
        runtime_kind: Some("local".into()),
        resume_id: None,
        ssh_config: None,
        custom_title: None,
        created_at: "2025-01-01T00:00:00Z".into(),
        saved_at: "2025-01-01T00:01:00Z".into(),
        has_output: false,
    }
}

fn provenance(session_id: &str, generation: u64, created_at_ms: u64) -> TerminalSessionProvenance {
    TerminalSessionProvenance {
        session_id: session_id.into(),
        daemon_generation: generation,
        birth_nonce: format!("nonce-{session_id}"),
        origin_instance_id: None,
        origin_layout_id: None,
        origin_tab_id: None,
        origin_terminal_pane_id: None,
        project_path: "/repo".into(),
        runtime_kind: "local".into(),
        cli_tool: "claude".into(),
        resume_id: None,
        created_at_ms,
    }
}

fn ids(repo: &SessionRestoreRepository) -> Vec<String> {
    let mut ids: Vec<String> = repo
        .load_sessions()
        .unwrap()
        .into_iter()
        .map(|s| s.session_id)
        .collect();
    ids.sort();
    ids
}

#[test]
fn session_restore_repository_matrix() {
    on_both(|side| {
        let repo = SessionRestoreRepository::new(side.db.clone());
        let mut owned = session("owned");
        owned.observer_instance_id = Some("inst-a".into());
        repo.save_sessions(&[session("a"), session("b"), owned.clone()])
            .unwrap();
        assert_eq!(ids(&repo), ["a", "b", "owned"], "{}", side.label);

        // Another instance's save does not overwrite a row it does not observe.
        let mut stolen = owned.clone();
        stolen.observer_instance_id = Some("inst-b".into());
        stolen.custom_title = Some("stolen".into());
        repo.save_sessions(&[stolen]).unwrap();
        let row = repo
            .load_sessions()
            .unwrap()
            .into_iter()
            .find(|s| s.session_id == "owned")
            .unwrap();
        assert!(row.custom_title.is_none(), "{}", side.label);
        repo.transfer_observation_owner("owned", "inst-b").unwrap();

        repo.save_provenance(&provenance("a", 7, 1_000)).unwrap();
        let mut missing = repo.list_sessions_missing_provenance().unwrap();
        missing.sort();
        assert_eq!(missing, ["b", "owned"], "{}", side.label);

        repo.clear_sessions().unwrap();
        assert!(repo.load_sessions().unwrap().is_empty(), "{}", side.label);
        repo.save_sessions(&[session("kept")]).unwrap();
        let on_disk = SessionRestoreRepository::new(side.desktop.clone());
        assert_eq!(ids(&on_disk), ["kept"], "{}", side.label);
    });
}

/// Seed: generation 7 rows `live`, `dead`, `young` (created after the grace cutoff),
/// generation 8 row `other`; then prune generation 7 with `live` alive.
fn prune(side: &Side) -> (usize, Vec<String>, Vec<String>) {
    let repo = SessionRestoreRepository::new(side.db.clone());
    let names = ["live", "dead", "young", "other"];
    repo.save_sessions(&names.map(session)).unwrap();
    let captured_at_ms = 10 * 60 * 1000;
    repo.save_provenance(&provenance("live", 7, 1_000)).unwrap();
    repo.save_provenance(&provenance("dead", 7, 1_000)).unwrap();
    repo.save_provenance(&provenance("young", 7, captured_at_ms - 1_000))
        .unwrap();
    repo.save_provenance(&provenance("other", 8, 1_000))
        .unwrap();
    let deleted = repo
        .prune_generation(7, captured_at_ms, &["live".to_string()])
        .unwrap();
    // Run twice: the desktop's TEMP table is cleared between runs.
    let again = repo
        .prune_generation(7, captured_at_ms, &["live".to_string()])
        .unwrap();
    assert_eq!(again, 0, "{}", side.label);
    let mut provenance_left: Vec<String> = side
        .desktop
        .connection()
        .unwrap()
        .prepare("SELECT session_id FROM terminal_session_provenance ORDER BY session_id")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    provenance_left.sort();
    (deleted, ids(&repo), provenance_left)
}

#[test]
fn prune_generation_gives_the_same_result_on_both_paths() {
    let desktop = prune(&leader());
    let daemon = prune(&follower());
    assert_eq!(desktop.0, 1, "only `dead` is stale");
    assert_eq!(desktop.1, ["live", "other", "young"]);
    assert_eq!(desktop.2, ["live", "other", "young"]);
    assert_eq!(desktop, daemon);
}

#[test]
fn session_restore_follower_write_outside_window_is_refused() {
    let side = follower();
    let repo = SessionRestoreRepository::new(side.db.clone());
    desktop_moves_past_window(&side);
    let error = repo.save_sessions(&[session("a")]).unwrap_err();
    assert!(error.contains("DB_SCHEMA_OUT_OF_WINDOW"), "{error}");
    let error = repo.prune_generation(7, 0, &[]).unwrap_err();
    assert!(error.contains("DB_FOLLOWER_READ_ONLY"), "{error}");
    assert!(SessionRestoreRepository::new(side.desktop.clone())
        .load_sessions()
        .unwrap()
        .is_empty());
}
