use super::*;
use crate::repository::Database;
use std::net::TcpListener;

fn make_service() -> RunnerService {
    let db = Arc::new(Database::new_in_memory().expect("db"));
    let repo = Arc::new(RunnerRepository::new(db));
    let monitor = Arc::new(ProcessMonitorService::new());
    RunnerService::new(repo, monitor)
}

fn draft(name: &str, project: &str) -> RunnerProfileDraft {
    RunnerProfileDraft {
        id: None,
        project_path: project.to_string(),
        workspace_name: Some("ws".to_string()),
        name: name.to_string(),
        command: "npm run dev".to_string(),
        cwd: project.to_string(),
        runtime_kind: "local".to_string(),
        wsl_distro: None,
        ssh_machine_id: None,
        env: Default::default(),
        expected_ports: vec![],
        tool_hint: Some("npm".to_string()),
    }
}

#[test]
fn upsert_creates_then_updates_profile() {
    let svc = make_service();
    let created = svc.upsert_profile(draft("dev", "/proj")).expect("create");
    assert!(!created.id.is_empty());

    let mut update = draft("dev", "/proj");
    update.id = Some(created.id.clone());
    update.command = "npm start".to_string();
    let updated = svc.upsert_profile(update).expect("update");
    assert_eq!(updated.id, created.id);
    assert_eq!(updated.command, "npm start");
    assert_eq!(updated.created_at, created.created_at);
}

#[test]
fn validate_rejects_empty_command() {
    let svc = make_service();
    let mut d = draft("dev", "/proj");
    d.command = "  ".to_string();
    assert!(svc.upsert_profile(d).is_err());
}

#[test]
fn validate_rejects_bad_runtime() {
    let svc = make_service();
    let mut d = draft("dev", "/proj");
    d.runtime_kind = "kubernetes".to_string();
    assert!(svc.upsert_profile(d).is_err());
}

#[test]
fn plan_launch_no_expected_ports_returns_start_direct() {
    let svc = make_service();
    let p = svc.upsert_profile(draft("dev", "/proj")).expect("create");
    let plan = svc.plan_launch(&p.id).expect("plan");
    assert!(plan.conflicts.is_empty());
    assert_eq!(
        plan.suggested_actions,
        vec![RunnerLaunchSuggestedAction::StartDirect]
    );
}

#[test]
fn plan_launch_detects_real_port_conflict() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().expect("addr").port();

    let svc = make_service();
    let mut d = draft("dev", "/proj");
    d.expected_ports = vec![port];
    let p = svc.upsert_profile(d).expect("create");

    let plan = svc.plan_launch(&p.id).expect("plan");
    assert!(
        plan.conflicts.iter().any(|c| c.port == port),
        "expected port {} to appear in conflicts (got {:?})",
        port,
        plan.conflicts
    );
    // The owner is the test process; it isn't registered in runner_instances
    // → suggestion should be InvestigateUnknown
    assert_eq!(
        plan.suggested_actions,
        vec![RunnerLaunchSuggestedAction::InvestigateUnknown]
    );
    drop(listener);
}

#[test]
fn register_instance_lifecycle() {
    let svc = make_service();
    let p = svc.upsert_profile(draft("dev", "/proj")).expect("create");

    let inst = svc
        .register_instance(
            Some(&p.id),
            "/proj",
            Some("ws"),
            Some("s1"),
            99999,
            "local",
            "npm run dev",
            "/proj",
        )
        .expect("register");
    assert_eq!(inst.status, RunnerInstanceStatus::Running);

    // profile.last_started_at should now be set
    let updated_profile = svc.get_profile(&p.id).expect("get").expect("some");
    assert!(updated_profile.last_started_at.is_some());

    svc.mark_instance_exited(&inst.id, Some(0), RunnerInstanceStatus::Exited)
        .expect("mark exited");
    let active = svc.list_active_instances(Some("/proj")).expect("list");
    assert!(active.iter().all(|i| i.id != inst.id));
}

#[test]
fn suggest_actions_kill_self_when_conflicts_share_profile() {
    let conflicts = vec![
        PortConflict {
            port: 5173,
            protocol: "tcp".to_string(),
            pid: 1,
            listen_addr: Some("0.0.0.0".to_string()),
            owning_instance_id: Some("i1".to_string()),
            owning_profile_id: Some("p1".to_string()),
            owning_profile_name: Some("dev".to_string()),
        },
        PortConflict {
            port: 5174,
            protocol: "tcp".to_string(),
            pid: 1,
            listen_addr: Some("0.0.0.0".to_string()),
            owning_instance_id: Some("i1".to_string()),
            owning_profile_id: Some("p1".to_string()),
            owning_profile_name: Some("dev".to_string()),
        },
    ];
    assert_eq!(
        RunnerService::suggest_actions(&conflicts, "p1"),
        vec![RunnerLaunchSuggestedAction::KillSelfThenStart]
    );
}

#[test]
fn suggest_actions_ask_when_different_profiles() {
    let conflicts = vec![
        PortConflict {
            port: 5173,
            protocol: "tcp".to_string(),
            pid: 1,
            listen_addr: None,
            owning_instance_id: Some("i1".to_string()),
            owning_profile_id: Some("p1".to_string()),
            owning_profile_name: Some("dev".to_string()),
        },
        PortConflict {
            port: 5174,
            protocol: "tcp".to_string(),
            pid: 2,
            listen_addr: None,
            owning_instance_id: Some("i2".to_string()),
            owning_profile_id: Some("p2".to_string()),
            owning_profile_name: Some("api".to_string()),
        },
    ];
    assert_eq!(
        RunnerService::suggest_actions(&conflicts, "p1"),
        vec![RunnerLaunchSuggestedAction::AskUserBeforeKill]
    );
}

#[test]
fn mark_exited_by_session_finds_and_marks() {
    let svc = make_service();
    let _inst1 = svc
        .register_instance(
            None,
            "/proj",
            None,
            Some("session-A"),
            111,
            "local",
            "cmd",
            "/proj",
        )
        .expect("register A");
    let _inst2 = svc
        .register_instance(
            None,
            "/proj",
            None,
            Some("session-B"),
            222,
            "local",
            "cmd",
            "/proj",
        )
        .expect("register B");

    let found = svc
        .mark_exited_by_session("session-A", Some(0))
        .expect("mark A");
    assert!(found, "should find and mark session-A");

    let active = svc.list_active_instances(None).expect("list");
    assert_eq!(active.len(), 1);
    assert_eq!(active[0].session_id.as_deref(), Some("session-B"));

    // unknown session_id should silently return false
    let missing = svc
        .mark_exited_by_session("nonexistent", None)
        .expect("mark missing");
    assert!(!missing, "should return false for unknown session");
}

#[test]
fn list_active_by_profile_returns_only_running() {
    let svc = make_service();
    let profile_a = svc
        .upsert_profile(draft("dev-a", "/proj-a"))
        .expect("profile a");
    let profile_b = svc
        .upsert_profile(draft("dev-b", "/proj-b"))
        .expect("profile b");

    let running = svc
        .register_instance(
            Some(&profile_a.id),
            "/proj-a",
            Some("ws"),
            Some("session-running"),
            111,
            "local",
            "cmd",
            "/proj-a",
        )
        .expect("running");
    let exited = svc
        .register_instance(
            Some(&profile_a.id),
            "/proj-a",
            Some("ws"),
            Some("session-exited"),
            222,
            "local",
            "cmd",
            "/proj-a",
        )
        .expect("exited");
    let _other_profile = svc
        .register_instance(
            Some(&profile_b.id),
            "/proj-b",
            Some("ws"),
            Some("session-other"),
            333,
            "local",
            "cmd",
            "/proj-b",
        )
        .expect("other");

    svc.mark_instance_exited(&exited.id, Some(0), RunnerInstanceStatus::Exited)
        .expect("mark exited");

    let active = svc
        .list_active_by_profile(&profile_a.id)
        .expect("active profile a");
    assert_eq!(active.len(), 1);
    assert_eq!(active[0].id, running.id);
}

#[test]
fn list_profiles_by_workspace_returns_profiles_for_reservations() {
    let svc = make_service();
    let mut profile_a = draft("dev-a", "/proj-a");
    profile_a.workspace_name = Some("workspace-a".to_string());
    profile_a.expected_ports = vec![1420, 5173];
    let mut profile_b = draft("dev-b", "/proj-b");
    profile_b.workspace_name = Some("workspace-a".to_string());
    profile_b.expected_ports = vec![48080];
    let mut profile_c = draft("dev-c", "/proj-c");
    profile_c.workspace_name = Some("workspace-b".to_string());

    let created_b = svc.upsert_profile(profile_b).expect("profile b");
    let created_c = svc.upsert_profile(profile_c).expect("profile c");
    let created_a = svc.upsert_profile(profile_a).expect("profile a");

    let profiles = svc
        .list_profiles_by_workspace("workspace-a")
        .expect("workspace profiles");
    let ids = profiles
        .iter()
        .map(|profile| profile.id.as_str())
        .collect::<Vec<_>>();
    assert_eq!(ids, vec![created_a.id.as_str(), created_b.id.as_str()]);
    assert!(!ids.contains(&created_c.id.as_str()));
    assert_eq!(profiles[0].expected_ports, vec![1420, 5173]);
    assert_eq!(profiles[1].expected_ports, vec![48080]);
}

#[test]
fn refresh_port_claims_for_self_pid() {
    // 用一个 TcpListener 模拟"已知 instance 在监听端口"
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().expect("addr").port();
    let self_pid = std::process::id();

    let svc = make_service();
    let inst = svc
        .register_instance(
            None,
            "/proj",
            None,
            Some("s1"),
            self_pid,
            "local",
            "test",
            "/proj",
        )
        .expect("register");

    let claims = svc.refresh_port_claims(&inst.id).expect("refresh");
    assert!(
        claims.iter().any(|c| c.port == port),
        "expected own listener port {} in claims",
        port
    );
    drop(listener);
}

/// 记录失败必须在发送信号之前返回，进程仍然存活。
#[cfg(unix)]
#[test]
fn kill_whose_exit_record_fails_returns_the_error() {
    let db = Arc::new(Database::new_in_memory().expect("db"));
    let svc = RunnerService::new(
        Arc::new(RunnerRepository::new(db.clone())),
        Arc::new(ProcessMonitorService::new()),
    );
    let mut child = std::process::Command::new("sleep")
        .arg("30")
        .spawn()
        .expect("spawn sleep");
    let inst = svc
        .register_instance(
            None,
            "/proj",
            None,
            None,
            child.id(),
            "local",
            "sleep 30",
            "/proj",
        )
        .expect("register");
    db.connection()
        .expect("conn")
        .execute_batch(
            "CREATE TRIGGER block_runner_updates BEFORE UPDATE ON runner_instances \
                 BEGIN SELECT RAISE(ABORT, 'runner_instances is not writable'); END;",
        )
        .expect("trigger");
    let result = svc.kill_instance(&inst.id);
    assert!(child.try_wait().unwrap().is_none());
    let _ = child.kill();
    let _ = child.wait();
    let error = result.expect_err("a failed exit record must not report success");
    assert!(error.contains("not writable"), "{error}");
    assert_eq!(
        svc.repo.get_instance(&inst.id).unwrap().unwrap().status,
        RunnerInstanceStatus::Running
    );
}
