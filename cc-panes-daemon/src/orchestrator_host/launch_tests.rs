//! Real term, follower, private PTY registry and HTTP. Only the external CLI is a fixture.
use super::*;
use cc_panes_core::services::RecoveryMode;

#[tokio::test]
async fn the_driver_obeys_the_grant_and_every_connected_desktop() {
    let env = Env::new();
    let (running, _, _) = host(&env).await;
    let workflows = running.control.workflows();
    let lease = workflows.lease().expect("term lease");
    assert!(lease.enforce);
    assert_eq!(lease.service.fence().unwrap().epoch, env.lease_row().epoch);
    assert_eq!(
        workflows.startup_recovery_mode(RecoveryMode::ExclusiveStartup),
        RecoveryMode::ExclusiveStartup
    );
    let link = running.control.host_link();
    assert!(workflows.may_drive());
    link.connection_opened(11, true);
    assert!(!workflows.may_drive());
    link.hello(11, 1, true, false);
    assert!(!workflows.may_drive());
    link.connection_opened(12, true);
    link.hello(12, 1, true, true);
    assert!(!workflows.may_drive());
    link.connection_closed(11);
    assert!(workflows.may_drive());
    stop(running).await;
    assert!(!workflows.may_drive());

    let env = Env::new();
    env.desktop_db
        .connection()
        .unwrap()
        .execute(
            "UPDATE orchestration_leases SET released_clean=0 WHERE name='orchestration'",
            [],
        )
        .unwrap();
    let (running, _, _) = host(&env).await;
    assert_eq!(
        running
            .control
            .workflows()
            .startup_recovery_mode(RecoveryMode::ExclusiveStartup),
        RecoveryMode::Shared,
    );
    stop(running).await;
}

#[tokio::test]
async fn launch_rest_authenticates_before_starting_a_session() {
    let env = Env::new();
    let (running, port, _) = host(&env).await;
    let body = json!({"projectPath":env.data_dir(), "prompt":"test", "cliTool":"codex"});
    let response = request(port, "POST", "/api/launch-task", &[], Some(&body)).await;
    assert_eq!(response.status, 401, "{}", response.body);
    assert!(running.control.snapshot().pending_launches.is_empty());
    stop(running).await;
}

#[cfg(unix)]
#[test]
fn launches_and_drives_a_workflow_without_a_desktop() {
    use std::os::unix::fs::PermissionsExt;
    use std::process::Command;
    const ISOLATED: &str = "CCPANES_TEST_ISOLATED_S9";
    if std::env::var_os(ISOLATED).is_none() {
        // No changes to the test runner's environment, shell init files or CLI homes.
        let dir = tempfile::tempdir().unwrap();
        let cli = dir.path().join("codex");
        std::fs::write(&cli, "#!/bin/sh\nexec /bin/cat\n").unwrap();
        std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o700)).unwrap();
        let output = Command::new(std::env::current_exe().unwrap())
            .arg("--exact")
            .arg(std::thread::current().name().unwrap())
            .arg("--nocapture")
            .env_clear()
            .env(ISOLATED, &cli)
            .env("HOME", dir.path())
            .env("SHELL", "/bin/sh")
            .env("PATH", format!("{}:/usr/bin:/bin", dir.path().display()))
            .env("CODEX_HOME", dir.path().join(".codex"))
            .env("TMPDIR", dir.path())
            .output()
            .unwrap();
        assert!(
            output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap()
        .block_on(run_isolated(std::env::var(ISOLATED).unwrap()));
}

#[cfg(unix)]
async fn run_isolated(cli: String) {
    use cc_panes_core::models::settings::CliLauncherOverride;
    use cc_panes_core::models::task_binding::{TaskBindingStatus, UpdateTaskBindingRequest};
    use cc_panes_core::models::workflow::{WorkflowStatus, WorkflowTaskStatus};
    use cc_panes_core::repository::{HistoryRepository, ProjectRepository};
    use cc_panes_core::services::{live_resume_session, LaunchHistoryService, ProjectService};
    let env = Env::new();
    let project = env.data_dir().join("repo");
    std::fs::create_dir(&project).unwrap();
    let project = project.to_str().unwrap();
    ProjectService::new(Arc::new(ProjectRepository::new(env.desktop_db.clone())))
        .add_project(project)
        .unwrap();
    let settings = SettingsService::new_with_config_path(env.data_dir().join("config.toml"));
    let mut cfg = settings.get_settings();
    cfg.cli_launchers
        .overrides
        .insert("codex".into(), CliLauncherOverride { command: cli });
    settings.update_settings(cfg).unwrap();
    let (running, port, token) = host(&env).await;
    let backend = &running.seed.terminal_backend;
    let core = Mcp::open(port, "/mcp", &token).await;
    let (failed, text) = core
        .call("open_terminal_tab", json!({"projectPath": project}))
        .await;
    assert!(!failed, "{text}");
    let shell: Value = serde_json::from_str(&text).unwrap_or_else(|_| panic!("{text}"));
    assert_eq!(shell["tabPending"], true);
    let sid = shell["sessionId"].as_str().unwrap();
    assert!(backend.get_session_status(sid).unwrap().is_some());
    assert_eq!(running.seed.daemon.session_claim_owner(sid), None);
    let birth: (String,String,String) = env.desktop_db.connection().unwrap().query_row(
        "SELECT birth_nonce,origin_tab_id,origin_terminal_pane_id FROM terminal_session_provenance WHERE session_id=?1",
        [sid], |row| Ok((row.get(0)?,row.get(1)?,row.get(2)?))
    ).unwrap();
    assert!(!birth.0.is_empty());
    let snapshot = running.control.snapshot();
    assert_eq!(snapshot.pending_launches.len(), 1);
    let event = &snapshot.pending_launches[0].payload;
    assert_eq!(event["tabId"], birth.1);
    assert_eq!(event["terminalPaneId"], birth.2);
    assert_eq!(event["sessionId"], sid);
    assert_eq!(event["daemonLaunch"], true);

    let bearer = format!("Bearer {token}");
    let reply = request(port, "POST", "/api/launch-task", &[("Authorization", &bearer)],
        Some(&json!({"projectPath":project,"cliTool":"codex","resumeId":"resume-s9","providerSelection":"none"}))).await;
    assert!((200..300).contains(&reply.status), "{}", reply.body);
    let resumed = reply.json()["sessionId"].as_str().unwrap().to_owned();
    let history =
        LaunchHistoryService::new(Arc::new(HistoryRepository::new(env.desktop_db.clone())));
    assert_eq!(
        live_resume_session::find_live_session_for_resume(
            backend.as_ref(),
            &history,
            "codex",
            "resume-s9"
        )
        .unwrap(),
        Some(resumed.clone())
    );
    assert_eq!(running.control.snapshot().pending_launches.len(), 2);

    let (failed, text) = core
        .call(
            "create_workflow",
            json!({
                "projectPath":project, "stages":[{"key":"stage","requiresApproval":true,
                    "tasks":[{"key":"job","prompt":"work","cliTool":"codex"}]}]
            }),
        )
        .await;
    assert!(!failed, "{text}");
    let created: Value = serde_json::from_str(&text).unwrap_or_else(|_| panic!("{text}"));
    let id = created["workflowId"].as_str().unwrap();
    let workflows = running.control.workflows();
    let current = || workflows.get(id).unwrap().unwrap();
    tokio::time::timeout(WAIT, async {
        while current().status != WorkflowStatus::WaitingApproval {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("driver reached approval");
    assert_eq!(running.control.snapshot().workflows[0].id, id);
    let (failed, text) = core
        .call("approve_stage", json!({"workflowId":id,"stageKey":"stage"}))
        .await;
    assert!(!failed, "{text}");
    let child = tokio::time::timeout(WAIT, async {
        loop {
            let status = current();
            assert_ne!(status.status, WorkflowStatus::Failed, "{status:?}");
            let job = &status.stages[0].tasks[0];
            if job.status == WorkflowTaskStatus::Running {
                break job.binding_id.clone().unwrap();
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("driver launched the child");
    let bindings =
        TaskBindingService::new(Arc::new(TaskBindingRepository::new(env.desktop_db.clone())));
    let child_session = bindings.get(&child).unwrap().unwrap().session_id.unwrap();
    assert!(running.control.outbox().contains(&child_session));
    bindings
        .update(
            &child,
            UpdateTaskBindingRequest {
                status: Some(TaskBindingStatus::Completed),
                completion_summary: Some("done".into()),
                ..Default::default()
            },
        )
        .unwrap();
    workflows.wake(id);
    tokio::time::timeout(WAIT, async {
        while current().status != WorkflowStatus::Done {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("workflow completed");
    // The same local daemon generation exposes the exact immutable evidence to
    // the desktop once it connects. The initial claim belongs to no instance.
    use axum::{
        body::{to_bytes, Body},
        http::Request,
    };
    use tower::ServiceExt;
    let api = crate::server::router(running.seed.daemon.clone());
    let evidence = api
        .oneshot(
            Request::builder()
                .uri(format!("/api/sessions/{sid}/provenance"))
                .header("Authorization", "Bearer test-token")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(evidence.status(), 200);
    let proof: Value =
        serde_json::from_slice(&to_bytes(evidence.into_body(), 65536).await.unwrap()).unwrap();
    assert_eq!(proof["birthNonce"], birth.0);
    assert_eq!(
        proof["daemonGeneration"],
        running.seed.daemon.status().started_at
    );

    // Runners use a separate coordinator. It must also publish off the async worker
    // and only announce a new runner once, even if the profile is started again.
    use cc_panes_core::repository::RunnerRepository;
    use cc_panes_core::services::{ProcessMonitorService, RunnerService};
    let runners = RunnerService::new(
        Arc::new(RunnerRepository::new(env.desktop_db.clone())),
        Arc::new(ProcessMonitorService::new()),
    );
    let profile = runners.upsert_profile(serde_json::from_value(json!({
        "projectPath":project,"cwd":project,"runtimeKind":"local","name":"runner","command":"echo hello"
    })).unwrap()).unwrap();
    let full = Mcp::open(port, "/mcp-full", &token).await;
    let (_, result) = full
        .call("start_runner", json!({"profileId":profile.id}))
        .await;
    let launched: Value = serde_json::from_str(&result).unwrap_or_else(|_| panic!("{result}"));
    let runner_id = launched["sessionId"].as_str().unwrap();
    assert!(running.control.outbox().contains(runner_id));
    let (_, again) = full
        .call("start_runner", json!({"profileId":profile.id}))
        .await;
    assert_eq!(
        serde_json::from_str::<Value>(&again).unwrap()["sessionId"],
        runner_id
    );
    assert_eq!(running.control.outbox().list().len(), 4);

    // A failed provenance write must reap the newly registered shell and never announce it.
    env.desktop_db.connection().unwrap().execute_batch(
        "CREATE TRIGGER deny_birth BEFORE INSERT ON terminal_session_provenance BEGIN SELECT RAISE(ABORT,'refused birth'); END;"
    ).unwrap();
    let count = running.control.outbox().list().len();
    let (_, refused) = core
        .call("open_terminal_tab", json!({"projectPath":project}))
        .await;
    assert!(refused.contains("refused birth"), "{refused}");
    assert_eq!(running.control.outbox().list().len(), count);
    assert_eq!(
        backend
            .get_all_status()
            .unwrap()
            .iter()
            .filter(|s| !s.status.is_terminal())
            .count(),
        4
    );

    for id in [sid, &resumed, &child_session, runner_id] {
        backend.kill(id).unwrap();
    }
    stop(running).await;
}
