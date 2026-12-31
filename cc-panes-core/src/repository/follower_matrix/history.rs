use super::{desktop_moves_past_window, follower, leader, Side};
use crate::repository::HistoryRepository;

fn add_pty(repo: &HistoryRepository, launch_id: &str, pty: &str) -> i64 {
    repo.add_with_pty_session(
        launch_id,
        "project",
        "/tmp/project",
        pty,
        "claude",
        "local",
        None,
        None,
        None,
        Some("/tmp/project"),
        None,
        None,
        None,
        None,
        None,
        None,
    )
    .unwrap()
}

/// Every public method once; returns a transcript so leader and follower can be compared.
fn exercise(side: &Side) -> Vec<String> {
    let repo = HistoryRepository::new(side.db.clone());
    let mut log = Vec::new();
    let plain = repo
        .add(
            "plain",
            "project",
            "/tmp/project",
            "codex",
            "local",
            None,
            Some("ws"),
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
    assert!(plain > 0, "{}", side.label);
    let a = add_pty(&repo, "launch-a", "pty-a");
    let b = add_pty(&repo, "launch-b", "pty-b");

    repo.update_session_id(plain, "resume-plain").unwrap();
    repo.update_resume_source(plain, "manual").unwrap();
    let started = repo
        .update_session_started(
            "launch-a", "pty-a", "resume-a", "claude", "local", None, None,
        )
        .unwrap();
    assert_eq!(started, Some(a), "{}", side.label);
    log.push(format!(
        "with_result {:?}",
        repo.update_session_started_with_result(
            "launch-a",
            "pty-a",
            "resume-a2",
            "claude",
            "local",
            None,
            None
        )
        .unwrap()
        .map(|r| (r.resume_session_id, r.resume_source))
    ));
    log.push(format!(
        "by_pty {:?}",
        repo.update_resume_session_with_source_by_pty("pty-a", "resume-a3", "osc-title")
            .unwrap()
            .map(|r| (r.resume_session_id, r.resume_source))
    ));
    log.push(format!(
        "by_pty_missing {:?}",
        repo.update_resume_session_with_source_by_pty("pty-none", "r", "osc-title")
            .unwrap()
            .is_none()
    ));
    log.push(format!(
        "bind {:?}",
        repo.bind_pty_session("plain", "pty-plain", "codex", Some("m"), None, None)
            .unwrap()
    ));
    log.push(format!(
        "clear_stale {:?}",
        repo.clear_session_identity_by_pty_if_matches("pty-a", "stale")
            .unwrap()
    ));
    log.push(format!(
        "failed {:?}",
        repo.mark_launch_failed_by_pty("pty-b", "native-cli-missing", Some("issued"))
            .unwrap()
    ));
    log.push(format!(
        "failed_missing {:?}",
        repo.mark_launch_failed_by_pty("pty-none", "x", None)
            .unwrap()
    ));
    log.push(format!(
        "wsl {:?}",
        repo.fill_wsl_distro_by_pty_if_null("pty-b", "Ubuntu")
            .unwrap()
    ));
    let upserted = repo
        .upsert_session_started(
            "launch-c",
            "pty-c",
            "resume-c",
            "claude",
            "local",
            None,
            None,
            "/tmp/project",
            "project",
            None,
        )
        .unwrap();
    assert!(upserted > b, "{}", side.label);
    log.push(format!(
        "upsert_src {:?}",
        repo.upsert_session_started_with_source(
            "launch-c",
            "pty-c",
            "resume-c2",
            "claude",
            "local",
            None,
            None,
            "/tmp/project",
            "project",
            None,
            "issued",
        )
        .map(|r| (
            r.record_id == upserted,
            r.resume_session_id,
            r.resume_source
        ))
        .unwrap()
    ));
    repo.update_last_prompt(a, "hello").unwrap();
    log.push(format!(
        "prompt_by_pty {:?}",
        repo.update_last_prompt_by_pty_session_id("pty-b", "hi")
            .unwrap()
            == Some(b)
    ));
    log.push(format!(
        "touch {:?}",
        repo.touch_by_session_id("resume-plain").unwrap() == Some(plain)
    ));

    log.push(format!(
        "last_prompts {:?}",
        repo.last_prompts_by_pty_session_ids(&["pty-a".to_string(), "ghost".to_string()])
            .unwrap()
    ));
    let record = repo.find_by_pty_session_id("pty-a").unwrap().unwrap();
    assert_eq!(
        record.last_prompt.as_deref(),
        Some("hello"),
        "{}",
        side.label
    );
    log.push(format!("find_pty {:?}", record.resume_session_id));
    log.push(format!(
        "find_resume {:?}",
        repo.find_by_resume_session_id("resume-c2")
            .unwrap()
            .map(|r| r.project_id)
    ));
    log.push(format!(
        "list_resume {}",
        repo.list_by_resume_session_id("resume-plain", 10)
            .unwrap()
            .len()
    ));
    let failed = repo.find_by_launch_id("launch-b").unwrap().unwrap();
    log.push(format!(
        "launch_b {:?} {:?} {:?}",
        failed.launch_status, failed.failure_reason, failed.wsl_distro
    ));
    log.push(format!(
        "clear_match {:?}",
        repo.clear_session_identity_by_pty_if_matches("pty-a", "resume-a3")
            .unwrap()
            .is_some()
    ));
    log.push(format!("list {}", repo.list(10).unwrap().len()));
    log.push(format!(
        "list_project {}",
        repo.list_by_project("/tmp/project", 10).unwrap().len()
    ));
    repo.delete_by_id(plain).unwrap();
    assert!(
        repo.find_by_launch_id("plain").unwrap().is_none(),
        "{}",
        side.label
    );

    let on_disk = HistoryRepository::new(side.desktop.clone());
    log.push(format!("disk {}", on_disk.list(10).unwrap().len()));
    repo.clear().unwrap();
    assert!(on_disk.list(10).unwrap().is_empty(), "{}", side.label);
    log
}

#[test]
fn history_repository_matrix() {
    let desktop = exercise(&leader());
    let daemon = exercise(&follower());
    assert_eq!(desktop, daemon);
    assert!(desktop.contains(&"list 4".to_string()), "{desktop:?}");
}

#[test]
fn history_follower_write_outside_window_is_refused() {
    let side = follower();
    let repo = HistoryRepository::new(side.db.clone());
    desktop_moves_past_window(&side);
    let error = repo
        .add_with_pty_session(
            "l", "p", "/tmp/p", "pty", "claude", "local", None, None, None, None, None, None, None,
            None, None, None,
        )
        .unwrap_err();
    assert!(error.contains("DB_SCHEMA_OUT_OF_WINDOW"), "{error}");
    // Reads still work on the read-only follower.
    assert!(repo.list(10).unwrap().is_empty());
    assert!(HistoryRepository::new(side.desktop.clone())
        .list(10)
        .unwrap()
        .is_empty());
}
