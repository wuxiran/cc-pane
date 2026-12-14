use super::{desktop_moves_past_window, follower, on_both};
use crate::models::{PortClaim, RunnerInstance, RunnerInstanceStatus, RunnerProfile};
use crate::repository::RunnerRepository;
use std::collections::HashMap;

fn profile(id: &str, project: &str) -> RunnerProfile {
    RunnerProfile {
        id: id.to_string(),
        project_path: project.to_string(),
        workspace_name: Some("ws".to_string()),
        name: format!("profile {id}"),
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

fn instance(id: &str, profile_id: Option<&str>, pid: u32) -> RunnerInstance {
    RunnerInstance {
        id: id.to_string(),
        profile_id: profile_id.map(str::to_string),
        project_path: "/proj".to_string(),
        workspace_name: Some("ws".to_string()),
        session_id: Some("sess-1".to_string()),
        root_pid: pid,
        runtime_kind: "local".to_string(),
        command: "cargo run".to_string(),
        cwd: "/proj".to_string(),
        started_at: "2026-05-24T00:00:00Z".to_string(),
        exited_at: None,
        exit_code: None,
        status: RunnerInstanceStatus::Running,
        metadata: None,
    }
}

fn claim(pid: u32, port: u16) -> PortClaim {
    PortClaim {
        id: 0,
        instance_id: None,
        pid,
        port,
        protocol: "tcp".to_string(),
        listen_addr: Some("127.0.0.1".to_string()),
        detected_at: "2026-05-24T00:00:01Z".to_string(),
    }
}

#[test]
fn runner_repository_matrix() {
    on_both(|side| {
        let repo = RunnerRepository::new(side.db.clone());
        repo.upsert_profile(&profile("p1", "/proj")).unwrap();
        repo.upsert_profile(&profile("p2", "/other")).unwrap();
        let mut changed = profile("p1", "/proj");
        changed.command = "npm start".to_string();
        repo.upsert_profile(&changed).unwrap();
        let got = repo.get_profile("p1").unwrap().unwrap();
        assert_eq!(got.command, "npm start", "{}", side.label);
        assert_eq!(got.expected_ports, vec![5173, 5174]);
        assert!(repo.get_profile("missing").unwrap().is_none());
        assert_eq!(repo.list_profiles_by_project("/proj").unwrap().len(), 1);
        assert_eq!(
            repo.list_profiles_by_workspace("ws").unwrap().len(),
            2,
            "{}",
            side.label
        );
        repo.touch_profile_last_started("p1", "2026-05-25T00:00:00Z")
            .unwrap();
        assert_eq!(
            repo.get_profile("p1")
                .unwrap()
                .unwrap()
                .last_started_at
                .as_deref(),
            Some("2026-05-25T00:00:00Z"),
            "{}",
            side.label
        );

        repo.record_instance_start(&instance("i1", Some("p1"), 4242))
            .unwrap();
        repo.record_instance_start(&instance("i2", None, 4343))
            .unwrap();
        assert_eq!(repo.get_instance("i1").unwrap().unwrap().root_pid, 4242);
        assert!(repo.get_instance("missing").unwrap().is_none());
        assert_eq!(
            repo.list_active_instances(None).unwrap().len(),
            2,
            "{}",
            side.label
        );
        assert_eq!(repo.list_active_instances(Some("/proj")).unwrap().len(), 2);
        assert_eq!(repo.list_active_by_profile("p1").unwrap().len(), 1);
        assert_eq!(
            repo.find_active_instance_by_pid(4343).unwrap().unwrap().id,
            "i2",
            "{}",
            side.label
        );

        // The transactional one: delete-then-insert of the instance's snapshot.
        repo.replace_port_claims_for_instance("i1", &[claim(4242, 5173), claim(4242, 5174)])
            .unwrap();
        assert_eq!(
            repo.list_claims_by_instance("i1").unwrap().len(),
            2,
            "{}",
            side.label
        );
        repo.replace_port_claims_for_instance("i1", &[claim(4242, 5174)])
            .unwrap();
        assert_eq!(
            repo.list_claims_by_instance("i1").unwrap().len(),
            1,
            "{}",
            side.label
        );
        assert!(repo.list_claims_by_port(5173).unwrap().is_empty());
        assert_eq!(repo.list_claims_by_port(5174).unwrap()[0].pid, 4242);

        repo.mark_instance_exited(
            "i2",
            "2026-05-24T01:00:00Z",
            Some(0),
            RunnerInstanceStatus::Exited,
        )
        .unwrap();
        let exited = repo.get_instance("i2").unwrap().unwrap();
        assert_eq!(
            exited.status,
            RunnerInstanceStatus::Exited,
            "{}",
            side.label
        );
        assert_eq!(exited.exit_code, Some(0));
        assert!(repo.find_active_instance_by_pid(4343).unwrap().is_none());
        assert_eq!(repo.list_active_instances(None).unwrap().len(), 1);

        repo.delete_profile("p2").unwrap();
        assert!(repo.get_profile("p2").unwrap().is_none(), "{}", side.label);

        let on_disk = RunnerRepository::new(side.desktop.clone());
        assert_eq!(
            on_disk.list_claims_by_instance("i1").unwrap().len(),
            1,
            "{}",
            side.label
        );
        assert_eq!(
            on_disk.get_instance("i2").unwrap().unwrap().status,
            RunnerInstanceStatus::Exited,
            "{}",
            side.label
        );
    });
}

#[test]
fn runner_follower_port_claims_outside_window_write_nothing() {
    let side = follower();
    let repo = RunnerRepository::new(side.db.clone());
    repo.record_instance_start(&instance("i1", None, 1))
        .unwrap();
    repo.replace_port_claims_for_instance("i1", &[claim(1, 5173)])
        .unwrap();
    desktop_moves_past_window(&side);
    let error = repo
        .replace_port_claims_for_instance("i1", &[claim(1, 6000)])
        .unwrap_err();
    assert!(error.contains("DB_SCHEMA_OUT_OF_WINDOW"), "{error}");
    let on_disk = RunnerRepository::new(side.desktop.clone());
    let claims = on_disk.list_claims_by_instance("i1").unwrap();
    assert_eq!(claims.len(), 1);
    assert_eq!(claims[0].port, 5173);
}
