use super::*;
use crate::models::{RunnerInstance, RunnerInstanceStatus, RunnerProfile};
use std::collections::HashMap;

fn db() -> Arc<Database> {
    Arc::new(Database::new_in_memory().expect("in-memory db"))
}

fn profile_fixture(id: &str, project: &str, name: &str) -> RunnerProfile {
    RunnerProfile {
        id: id.to_string(),
        project_path: project.to_string(),
        workspace_name: Some("ws".to_string()),
        name: name.to_string(),
        command: "npm run dev".to_string(),
        cwd: project.to_string(),
        runtime_kind: "local".to_string(),
        wsl_distro: None,
        ssh_machine_id: None,
        env: HashMap::from([("NODE_ENV".to_string(), "development".to_string())]),
        expected_ports: vec![5173, 5174],
        tool_hint: Some("npm".to_string()),
        last_started_at: None,
        created_at: "2026-05-24T00:00:00Z".to_string(),
        updated_at: "2026-05-24T00:00:00Z".to_string(),
    }
}

fn instance_fixture(id: &str, project: &str, pid: u32) -> RunnerInstance {
    RunnerInstance {
        id: id.to_string(),
        profile_id: None,
        project_path: project.to_string(),
        workspace_name: Some("ws".to_string()),
        session_id: Some("sess-1".to_string()),
        root_pid: pid,
        runtime_kind: "local".to_string(),
        command: "cargo run".to_string(),
        cwd: project.to_string(),
        started_at: "2026-05-24T00:00:00Z".to_string(),
        exited_at: None,
        exit_code: None,
        status: RunnerInstanceStatus::Running,
        metadata: None,
    }
}

#[test]
fn upsert_and_get_profile() {
    let repo = RunnerRepository::new(db());
    let p = profile_fixture("p1", "/proj", "frontend dev");
    repo.upsert_profile(&p).unwrap();
    let got = repo.get_profile("p1").unwrap().unwrap();
    assert_eq!(got.name, "frontend dev");
    assert_eq!(got.expected_ports, vec![5173, 5174]);
    assert_eq!(got.env.get("NODE_ENV").unwrap(), "development");
}

#[test]
fn upsert_updates_existing() {
    let repo = RunnerRepository::new(db());
    let mut p = profile_fixture("p1", "/proj", "frontend dev");
    repo.upsert_profile(&p).unwrap();
    p.command = "npm start".to_string();
    p.updated_at = "2026-05-25T00:00:00Z".to_string();
    repo.upsert_profile(&p).unwrap();
    let got = repo.get_profile("p1").unwrap().unwrap();
    assert_eq!(got.command, "npm start");
    assert_eq!(got.updated_at, "2026-05-25T00:00:00Z");
}

#[test]
fn list_profiles_orders_by_last_started() {
    let repo = RunnerRepository::new(db());
    let mut a = profile_fixture("a", "/proj", "older");
    a.last_started_at = Some("2026-05-20T00:00:00Z".to_string());
    let mut b = profile_fixture("b", "/proj", "newer");
    b.last_started_at = Some("2026-05-23T00:00:00Z".to_string());
    repo.upsert_profile(&a).unwrap();
    repo.upsert_profile(&b).unwrap();
    let list = repo.list_profiles_by_project("/proj").unwrap();
    assert_eq!(list.len(), 2);
    assert_eq!(list[0].id, "b");
    assert_eq!(list[1].id, "a");
}

#[test]
fn delete_profile_works() {
    let repo = RunnerRepository::new(db());
    let p = profile_fixture("p1", "/proj", "frontend dev");
    repo.upsert_profile(&p).unwrap();
    repo.delete_profile("p1").unwrap();
    assert!(repo.get_profile("p1").unwrap().is_none());
}

#[test]
fn unique_project_name_constraint() {
    let repo = RunnerRepository::new(db());
    let a = profile_fixture("a", "/proj", "same");
    let b = profile_fixture("b", "/proj", "same");
    repo.upsert_profile(&a).unwrap();
    assert!(
        repo.upsert_profile(&b).is_err(),
        "UNIQUE constraint should reject duplicate (project, name)"
    );
}

#[test]
fn record_and_mark_instance() {
    let repo = RunnerRepository::new(db());
    let inst = instance_fixture("i1", "/proj", 1234);
    repo.record_instance_start(&inst).unwrap();
    let got = repo.get_instance("i1").unwrap().unwrap();
    assert_eq!(got.root_pid, 1234);
    assert_eq!(got.status, RunnerInstanceStatus::Running);

    repo.mark_instance_exited(
        "i1",
        "2026-05-24T01:00:00Z",
        Some(0),
        RunnerInstanceStatus::Exited,
    )
    .unwrap();
    let got = repo.get_instance("i1").unwrap().unwrap();
    assert_eq!(got.status, RunnerInstanceStatus::Exited);
    assert_eq!(got.exit_code, Some(0));
    assert_eq!(got.exited_at.as_deref(), Some("2026-05-24T01:00:00Z"));
}

#[test]
fn list_active_filters_running() {
    let repo = RunnerRepository::new(db());
    repo.record_instance_start(&instance_fixture("i1", "/a", 1))
        .unwrap();
    repo.record_instance_start(&instance_fixture("i2", "/b", 2))
        .unwrap();
    repo.mark_instance_exited(
        "i1",
        "2026-05-24T01:00:00Z",
        Some(0),
        RunnerInstanceStatus::Exited,
    )
    .unwrap();

    let active_all = repo.list_active_instances(None).unwrap();
    assert_eq!(active_all.len(), 1);
    assert_eq!(active_all[0].id, "i2");

    let active_proj_b = repo.list_active_instances(Some("/b")).unwrap();
    assert_eq!(active_proj_b.len(), 1);
    let active_proj_a = repo.list_active_instances(Some("/a")).unwrap();
    assert!(active_proj_a.is_empty());
}

#[test]
fn port_claims_replace_and_cascade() {
    let repo = RunnerRepository::new(db());
    repo.record_instance_start(&instance_fixture("i1", "/proj", 1234))
        .unwrap();

    let claims = vec![
        PortClaim {
            id: 0,
            instance_id: Some("i1".to_string()),
            pid: 1234,
            port: 5173,
            protocol: "tcp".to_string(),
            listen_addr: Some("0.0.0.0".to_string()),
            detected_at: "2026-05-24T00:00:00Z".to_string(),
        },
        PortClaim {
            id: 0,
            instance_id: Some("i1".to_string()),
            pid: 1234,
            port: 5174,
            protocol: "tcp".to_string(),
            listen_addr: Some("127.0.0.1".to_string()),
            detected_at: "2026-05-24T00:00:00Z".to_string(),
        },
    ];
    repo.replace_port_claims_for_instance("i1", &claims)
        .unwrap();
    let got = repo.list_claims_by_instance("i1").unwrap();
    assert_eq!(got.len(), 2);
    assert_eq!(got[0].port, 5173);
    assert_eq!(got[1].port, 5174);

    let by_port = repo.list_claims_by_port(5173).unwrap();
    assert_eq!(by_port.len(), 1);
    assert_eq!(by_port[0].pid, 1234);

    // Cascade delete: delete instance, claims should disappear (need FK pragma)
    // SQLite's ON DELETE CASCADE requires `PRAGMA foreign_keys = ON`
    // Not enabled in this codebase—test should not assume cascade.
    // We only test explicit replace_port_claims_for_instance(empty)
    repo.replace_port_claims_for_instance("i1", &[]).unwrap();
    assert!(repo.list_claims_by_instance("i1").unwrap().is_empty());
}

#[test]
fn replace_claims_idempotent_on_same_pid_port_protocol() {
    let repo = RunnerRepository::new(db());
    repo.record_instance_start(&instance_fixture("i1", "/proj", 1234))
        .unwrap();
    let claim = PortClaim {
        id: 0,
        instance_id: Some("i1".to_string()),
        pid: 1234,
        port: 5173,
        protocol: "tcp".to_string(),
        listen_addr: Some("0.0.0.0".to_string()),
        detected_at: "2026-05-24T00:00:00Z".to_string(),
    };
    repo.replace_port_claims_for_instance("i1", std::slice::from_ref(&claim))
        .unwrap();
    repo.replace_port_claims_for_instance("i1", &[claim])
        .unwrap();
    assert_eq!(repo.list_claims_by_instance("i1").unwrap().len(), 1);
}

#[test]
fn touch_profile_last_started() {
    let repo = RunnerRepository::new(db());
    let p = profile_fixture("p1", "/proj", "frontend dev");
    repo.upsert_profile(&p).unwrap();
    repo.touch_profile_last_started("p1", "2026-05-25T10:00:00Z")
        .unwrap();
    let got = repo.get_profile("p1").unwrap().unwrap();
    assert_eq!(got.last_started_at.as_deref(), Some("2026-05-25T10:00:00Z"));
    assert_eq!(got.updated_at, "2026-05-25T10:00:00Z");
}

#[test]
fn list_active_by_profile_returns_only_running_for_profile() {
    let repo = RunnerRepository::new(db());
    let mut profile_a = profile_fixture("profile-a", "/proj-a", "dev-a");
    profile_a.workspace_name = Some("ws-a".to_string());
    let mut profile_b = profile_fixture("profile-b", "/proj-b", "dev-b");
    profile_b.workspace_name = Some("ws-a".to_string());
    repo.upsert_profile(&profile_a).unwrap();
    repo.upsert_profile(&profile_b).unwrap();

    let mut running_a = instance_fixture("inst-running-a", "/proj-a", 1001);
    running_a.profile_id = Some("profile-a".to_string());
    running_a.session_id = Some("session-running-a".to_string());
    let mut exited_a = instance_fixture("inst-exited-a", "/proj-a", 1002);
    exited_a.profile_id = Some("profile-a".to_string());
    exited_a.session_id = Some("session-exited-a".to_string());
    let mut running_b = instance_fixture("inst-running-b", "/proj-b", 1003);
    running_b.profile_id = Some("profile-b".to_string());
    running_b.session_id = Some("session-running-b".to_string());

    repo.record_instance_start(&running_a).unwrap();
    repo.record_instance_start(&exited_a).unwrap();
    repo.record_instance_start(&running_b).unwrap();
    repo.mark_instance_exited(
        "inst-exited-a",
        "2026-05-24T01:00:00Z",
        Some(0),
        RunnerInstanceStatus::Exited,
    )
    .unwrap();

    let active = repo.list_active_by_profile("profile-a").unwrap();
    assert_eq!(active.len(), 1);
    assert_eq!(active[0].id, "inst-running-a");
}

#[test]
fn list_profiles_by_workspace_returns_matching_profiles() {
    let repo = RunnerRepository::new(db());
    let mut profile_a = profile_fixture("profile-a", "/proj-a", "dev-a");
    profile_a.workspace_name = Some("ws-a".to_string());
    profile_a.expected_ports = vec![1420, 5173];
    let mut profile_b = profile_fixture("profile-b", "/proj-b", "dev-b");
    profile_b.workspace_name = Some("ws-a".to_string());
    profile_b.expected_ports = vec![48080];
    let mut profile_c = profile_fixture("profile-c", "/proj-c", "dev-c");
    profile_c.workspace_name = Some("ws-b".to_string());

    repo.upsert_profile(&profile_b).unwrap();
    repo.upsert_profile(&profile_c).unwrap();
    repo.upsert_profile(&profile_a).unwrap();

    let profiles = repo.list_profiles_by_workspace("ws-a").unwrap();
    let ids = profiles
        .iter()
        .map(|profile| profile.id.as_str())
        .collect::<Vec<_>>();
    assert_eq!(ids, vec!["profile-a", "profile-b"]);
    assert_eq!(profiles[0].expected_ports, vec![1420, 5173]);
    assert_eq!(profiles[1].expected_ports, vec![48080]);
}
