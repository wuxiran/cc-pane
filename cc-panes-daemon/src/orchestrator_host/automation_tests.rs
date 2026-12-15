//! Real host, file storage and HTTP. Only the ACP executable is simulated.
use super::super::supervisor_tests::spawn_with_seed;
use super::*;
use cc_panes_core::services::automation_service::AUTOMATION_HOST_FIELD;

#[tokio::test]
async fn automation_switch_off_leaves_the_bridge_and_manifest_unchanged() {
    let env = Env::new();
    let (running, port, token) = host(&env).await;
    assert!(env.manifest().unwrap().get(AUTOMATION_HOST_FIELD).is_none());
    let bearer = format!("Bearer {token}");
    let reply = request(
        port,
        "GET",
        "/automations",
        &[("Authorization", &bearer)],
        None,
    )
    .await;
    assert_eq!(reply.status, 503);
    assert_eq!(reply.json()["code"], "HOST_UNAVAILABLE");
    stop(running).await;
}

#[cfg(unix)]
#[test]
fn daemon_automation_runs_without_a_desktop_and_uses_real_acp_framing() {
    const FLAG: &str = "CCPANES_ISOLATED_AUTOMATION_TEST";
    if std::env::var_os(FLAG).is_none() {
        let dir = tempfile::tempdir().unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                std::thread::current().name().unwrap(),
                "--nocapture",
            ])
            .env_clear()
            .current_dir(dir.path())
            .env(FLAG, "1")
            .env("PATH", "/usr/bin:/bin")
            .env("TMPDIR", dir.path())
            .env("HOME", dir.path())
            .env("CCPANES_CONFIG_DIR", dir.path().join("config"))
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
        .block_on(isolated());
}

#[cfg(unix)]
async fn isolated() {
    use std::fs;
    let env = Env::new();
    let (mut seed, events) = test_seed(env.data_dir());
    Arc::get_mut(&mut seed).unwrap().automations_enabled = true;
    assert!(!seed.acp_enabled, "independent of the public ACP switch");
    let chats = env.data_dir().join("agent-chats");
    fs::create_dir_all(&chats).unwrap();
    let adapter = r#"
    while IFS= read -r line; do
      id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
      case "$line" in
       *'"method":"initialize"'*) result='{"protocolVersion":1,"agentCapabilities":{}}' ;;
       *'"method":"session/new"'*) result='{"sessionId":"automation-fixture"}' ;;
       *'"method":"session/prompt"'*) printf 'one\n' >> prompts.txt; result='{"stopReason":"end_turn"}' ;;
       *) continue ;;
      esac
      printf '{"jsonrpc":"2.0","id":%s,"result":%s}\n' "$id" "$result"
    done
    "#;
    fs::write(chats.join("engines.json"), json!([{"id":"local-fixture","label":"fixture","executable":"/bin/sh","args":["-c",adapter]}]).to_string()).unwrap();
    let defs = env.data_dir().join("automations/defs");
    fs::create_dir_all(&defs).unwrap();
    let due = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
        - 1000;
    let def = json!({"id":"sample","name":"sample","engineId":"local-fixture","prompt":"fixture",
        "autoApprove":false,"schedule":"*/5 * * * *","cwd":env.data_dir(),"nextRunAt":due});
    fs::write(defs.join("sample.json"), def.to_string()).unwrap();
    let control = Arc::new(OrchestratorControl::default());
    let mut running = spawn_with_seed(
        &env,
        OrchestratorHostMode::Auto,
        test_timings(),
        control,
        TermHooks::default(),
        seed,
    );
    let (_, port) = wait_hosting(&mut running.status).await;
    assert_eq!(env.manifest().unwrap()[AUTOMATION_HOST_FIELD], "daemon");
    let session = format!(
        "Bearer {}",
        orchestrator_manifest::read_active_endpoint(env.data_dir())
            .unwrap()
            .1
    );
    let bridge = format!(
        "Bearer {}",
        orchestrator_manifest::read_active_bridge_endpoint(env.data_dir())
            .unwrap()
            .1
    );
    assert_eq!(
        request(
            port,
            "POST",
            "/automations/sample/run",
            &[("Authorization", &session)],
            None
        )
        .await
        .status,
        401
    );
    assert_eq!(
        request(port, "GET", "/automations", &[], None).await.status,
        401
    );
    let headers = [("Authorization", bridge.as_str())];
    // The daemon must not touch a subscription login or the DSH provider store.
    for engine in ["claude", "dsh"] {
        let mut only = def.clone();
        only["id"] = json!(engine);
        only["engineId"] = json!(engine);
        fs::write(defs.join(format!("{engine}.json")), only.to_string()).unwrap();
        let offline = request(
            port,
            "POST",
            &format!("/automations/{engine}/run"),
            &headers,
            None,
        )
        .await;
        assert_eq!(offline.status, 503);
        assert_eq!(offline.json()["code"], "HOST_UNAVAILABLE");
        assert!(!env
            .data_dir()
            .join(format!("automations/runs/{engine}.jsonl"))
            .exists());
    }
    let wait_count = |n| async move {
        tokio::time::timeout(WAIT, async {
            loop {
                let response =
                    request(port, "GET", "/automations/sample/runs", &headers, None).await;
                assert_eq!(response.status, 200, "{}", response.body);
                let runs = response.json();
                if runs.as_array().unwrap().len() == n {
                    assert_eq!(runs[0]["status"], "completed", "{runs}");
                    assert_eq!(runs[0]["stopReason"], "end_turn");
                    break;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .expect("headless automation completed");
    };
    wait_count(1).await;
    assert_eq!(
        request(port, "POST", "/automations/sample/run", &headers, None)
            .await
            .status,
        202
    );
    wait_count(2).await;
    // The real Tauri command uses this client. Rejecting local admission makes
    // this fail if it ever launches a second adapter instead of forwarding.
    use cc_panes_core::services::{
        automation_engine::AcpAutomationEngine, automation_service::AutomationService,
    };
    let engine = AcpAutomationEngine {
        paths: running.seed.app_paths.clone(),
        acp: running.seed.shared_acp(),
        events: events.clone(),
        dsh: None,
    };
    let ui = Arc::new(
        AutomationService::new(
            env.data_dir().join("automations"),
            tokio::runtime::Handle::current(),
            Arc::new(engine),
            events.clone(),
            || Err("unexpected desktop execution".into()),
        )
        .follow_host(env.data_dir().to_owned()),
    );
    ui.run_from_desktop("sample").await.unwrap();
    wait_count(3).await;
    assert_eq!(
        fs::read_to_string(env.data_dir().join("prompts.txt")).unwrap(),
        "one\none\none\n"
    );
    let mut disabled = def.clone();
    disabled["id"] = json!("");
    disabled["enabled"] = json!(false);
    let create = request(port, "POST", "/automations", &headers, Some(&disabled)).await;
    assert_eq!(create.status, 200, "{}", create.body);
    let saved = create.json();
    let path = format!("/automations/{}", saved["id"].as_str().unwrap());
    let detail = request(port, "GET", &path, &headers, None).await;
    assert_eq!(detail.json(), saved);
    assert_eq!(
        request(port, "DELETE", &path, &headers, None).await.status,
        405
    );
    assert_eq!(
        request(
            port,
            "POST",
            &format!("{path}/enabled"),
            &headers,
            Some(&json!({"enabled":true}))
        )
        .await
        .json()["enabled"],
        true
    );
    assert!(events
        .events
        .lock()
        .iter()
        .any(|(name, _)| name == "automations-changed"));
    // Once an idle shutdown has begun, no run is admitted: no adapter prompt,
    // no run record.
    let work = running.seed.daemon.hosted_work();
    tokio::time::timeout(WAIT, async {
        while !work.stop_if_idle(|| true) {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("no automation run in flight");
    let refused = request(port, "POST", "/automations/sample/run", &headers, None).await;
    assert_eq!(refused.status, 503, "{}", refused.body);
    tokio::time::sleep(Duration::from_millis(200)).await;
    wait_count(3).await;
    assert_eq!(
        fs::read_to_string(env.data_dir().join("prompts.txt")).unwrap(),
        "one\none\none\n"
    );
    stop(running).await;
}
