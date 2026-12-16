use super::*;

#[test]
fn orchestrator_host_args_are_empty_unless_the_switch_is_auto() {
    let mut settings =
        cc_panes_core::models::orchestrator_settings::OrchestratorSettings::default();
    assert!(orchestrator_host_args_for(&settings, None, None).is_empty());
    assert!(
        !orchestrator_host_args_for(&settings, Some("auto"), None).is_empty(),
        "the env override turns it on"
    );
    settings.host = "auto".to_string();
    settings.bind_mode = "loopback".to_string();
    assert!(orchestrator_host_args_for(&settings, Some("desktop"), None).is_empty());
    let fixed = cc_panes_core::utils::orchestrator_manifest::ORCHESTRATOR_FIXED_PORT;
    assert_eq!(
        orchestrator_host_args_for(&settings, None, None),
        vec![
            "--orchestrator-host".to_string(),
            "--orchestrator-port".to_string(),
            fixed.to_string(),
            "--orchestrator-bind-mode".to_string(),
            "loopback".to_string(),
        ]
    );
    assert_eq!(
        orchestrator_host_args_for(&settings, None, Some("40001"))[2],
        "40001"
    );
    assert_eq!(
        orchestrator_host_args_for(&settings, None, Some("0"))[2],
        fixed.to_string(),
        "an invalid escape hatch falls back to the fixed port"
    );
}

#[test]
fn auto_replaces_only_idle_unshared_non_host_daemon() {
    use cc_panes_core::services::DaemonOrchestratorStatus as Status;
    let status = Status::disabled("notRequested");
    let can_start = needs_host_restart(true, Some(&status), None, false);
    assert!(can_start);
    assert!(!needs_host_restart(false, Some(&status), None, false));
    assert!(!needs_host_restart(true, Some(&status), None, true));
    assert!(!needs_host_restart(true, Some(&status), Some("OFF"), false));
    assert!(!needs_host_restart(true, None, None, false));
    for reason in ["hardOff", "underWsl", "noPort", "unknown"] {
        assert!(!needs_host_restart(
            true,
            Some(&Status::disabled(reason)),
            None,
            false
        ));
    }
    let check = |sessions, clients| {
        decide_daemon_upgrade(
            "a",
            Some("a"),
            false,
            can_start,
            sessions,
            Some(clients),
            false,
        )
    };
    assert!(check(0, 0).is_some());
    assert!(check(1, 0).is_none());
    assert!(check(0, 1).is_none());
}

#[test]
fn daemon_upgrade_compares_binary_identity_and_preserves_live_clients() {
    assert!(decide_daemon_upgrade("new", Some("old"), false, false, 0, Some(0), false).is_some());
    assert!(decide_daemon_upgrade("new", Some("new"), false, false, 0, Some(0), false).is_none());
    // Legacy identity must not be mistaken for "current", regardless of mtimes.
    assert!(decide_daemon_upgrade("new", None, false, false, 0, Some(0), false).is_some());
    assert!(decide_daemon_upgrade("new", Some("old"), false, false, 1, Some(1), true).is_none());
    assert!(decide_daemon_upgrade("new", None, false, false, 1, Some(1), true).is_none());
    assert!(decide_daemon_upgrade("new", Some("old"), false, false, 0, Some(1), false).is_none());
    assert!(decide_daemon_upgrade("new", Some("old"), false, false, 0, Some(2), true).is_none());
    assert!(decide_daemon_upgrade("new", Some("old"), false, false, 0, Some(1), true).is_some());
    assert!(decide_daemon_upgrade("new", Some("old"), false, false, 0, None, false).is_some());
    // macOS TCC 归属漂移：同一份二进制也要在空闲时换掉，但有活会话/其他桌面实例时保住。
    assert!(decide_daemon_upgrade("new", Some("new"), true, false, 0, Some(0), false).is_some());
    assert!(decide_daemon_upgrade("new", Some("new"), true, false, 2, Some(0), false).is_none());
    assert!(decide_daemon_upgrade("new", Some("new"), true, false, 0, Some(1), false).is_none());
}

/// daemon 起不来时失败会连续到来。没有节流就会每次操作都 spawn 一个进程，
/// 把「连不上」变成「刷出一堆僵尸」。
#[test]
fn reconnect_throttle_window_boundaries() {
    let now = Instant::now();

    assert!(
        should_attempt_reconnect(None, now),
        "首次没有上次记录，必须允许尝试"
    );
    assert!(
        !should_attempt_reconnect(Some(now), now),
        "同一时刻的连续失败必须被拒"
    );
    assert!(
        !should_attempt_reconnect(
            Some(now - (RECONNECT_THROTTLE - Duration::from_millis(1))),
            now
        ),
        "窗口内差 1ms 也应被拒"
    );
    assert!(
        should_attempt_reconnect(Some(now - RECONNECT_THROTTLE), now),
        "刚好到窗口边界应放行"
    );
}

#[test]
fn workspace_candidates_include_debug_and_release_paths() {
    let candidates = workspace_daemon_candidates("cc-panes-daemon");

    assert!(candidates
        .iter()
        .any(|path| path.ends_with(Path::new("target/debug/cc-panes-daemon"))));
    assert!(candidates
        .iter()
        .any(|path| path.ends_with(Path::new("target/release/cc-panes-daemon"))));
}

#[test]
fn daemon_binary_name_uses_platform_extension() {
    let name = daemon_binary_name();
    if cfg!(windows) {
        assert_eq!(name, "cc-panes-daemon.exe");
    } else {
        assert_eq!(name, "cc-panes-daemon");
    }
}

#[test]
fn resolve_daemon_binary_uses_resource_binaries_dir() {
    let dir = tempfile::tempdir().expect("tempdir");
    let binaries_dir = dir.path().join("binaries");
    std::fs::create_dir_all(&binaries_dir).expect("binaries dir");
    let daemon = binaries_dir.join(daemon_binary_name());
    std::fs::write(&daemon, "fake daemon").expect("daemon file");

    let resolved = resolve_daemon_binary(Some(dir.path())).expect("resolved daemon");

    assert_eq!(resolved, daemon);
}

#[test]
fn merge_path_entries_prefers_primary_and_dedupes() {
    assert_eq!(
        merge_path_entries("/a:/b", "/b:/c"),
        "/a:/b:/c",
        "primary 顺序在前，重复项去掉"
    );
    assert_eq!(merge_path_entries("", "/x:/y"), "/x:/y");
    assert_eq!(merge_path_entries("/x", ""), "/x");
    assert_eq!(merge_path_entries("", ""), "");
}
