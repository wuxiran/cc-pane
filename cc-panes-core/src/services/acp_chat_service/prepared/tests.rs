use super::*;
use crate::services::{AcpChatPhase, UserPrompt};
use serde_json::json;

fn save_grant(path: &Path, acp: bool, prepared: bool, redact: bool) {
    fs::write(path, format!("[orchestrator.background]\nacp={acp}\npreparedEngines={prepared}\n[privacy]\nredactGateway={redact}\n")).unwrap();
}

#[test]
fn daemon_acp_prepared_is_opt_in_and_does_not_skip_privacy_settings() {
    let temp = tempfile::tempdir().unwrap();
    let paths = AppPaths::with_config_dir(temp.path().to_owned(), None);
    let config = temp.path().join("config.toml");
    save_grant(&config, true, true, false);
    for engine in ["claude", "dsh"] {
        assert!(PreparedEngine::resolve(false, engine, &paths, &config).is_none());
    }
    save_grant(&config, true, true, true);
    assert!(PreparedEngine::resolve(true, "claude", &paths, &config).is_none());
    assert!(PreparedEngine::resolve(true, "dsh", &paths, &config).is_none());
    assert!(PreparedEngine::resolve(true, "other", &paths, &config).is_none());
    assert!(!paths.data_dir().join("dsh-home").exists());
}

#[test]
fn daemon_acp_prepared_claude_uses_pinned_local_entry_without_auth_overrides() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("node_modules");
    let (name, version) = CLAUDE_ACP_PACKAGE.rsplit_once('@').unwrap();
    let package = root.join(name);
    fs::create_dir_all(&package).unwrap();
    let node = temp.path().join("node");
    fs::write(&node, "").unwrap();
    let manifest = |v: &str, path: &str| {
        fs::write(
            package.join("package.json"),
            json!({
                "name":name,"version":v,"bin":{"claude-agent-acp":path}
            })
            .to_string(),
        )
        .unwrap();
    };
    manifest(version, "adapter.js");
    assert!(claude_entry(&root).is_none());
    fs::write(package.join("adapter.js"), "").unwrap();
    manifest("0.0.0", "adapter.js");
    assert!(claude_entry(&root).is_none());
    manifest(version, "../../../node");
    assert!(claude_entry(&root).is_none());
    manifest(version, "adapter.js");
    let entry = claude_entry(&root).unwrap();
    let spec = Adapter::claude(&node, &entry)
        .unwrap()
        .into_spec("project".into(), Some("saved".into()));
    assert_eq!(spec.command, node.to_str().unwrap());
    assert_eq!(spec.args, [entry.to_str().unwrap()]);
    assert_eq!(spec.resume_acp_session_id.as_deref(), Some("saved"));
    assert!(spec.env.is_empty() && spec.env_remove.is_empty());
    assert!(spec.auto_approve_kinds.is_empty() && spec.remote.is_none());
    assert!(spec.launch_profile_id.is_none());
}

#[test]
fn daemon_acp_prepared_dsh_requires_installed_bundles_and_a_local_entry() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path();
    let dir = home.join("profiles/acp");
    fs::create_dir_all(&dir).unwrap();
    let bundles = ["@deepseek-ai/dsh-base", "@deepseek-ai/dsh-acp-app"];
    fs::write(
        dir.join("package.json"),
        json!({"dsh":{"profile":{"bundles":bundles}}}).to_string(),
    )
    .unwrap();
    for bundle in bundles {
        assert!(installed_profile(home).is_none());
        let path = dir.join("node_modules").join(bundle);
        fs::create_dir_all(&path).unwrap();
        fs::write(path.join("package.json"), "{}").unwrap();
    }
    let profile = installed_profile(home).unwrap();
    assert_eq!(profile, "acp");
    let node = home.join("node");
    fs::write(&node, "").unwrap();
    let mut command = DshCommand {
        program: node,
        prefix_args: vec![],
        node_bin_dir: Some(home.to_owned()),
        node_version: None,
        dsh_version: None,
    };
    assert!(Adapter::dsh(home, profile, command.clone()).is_none());
    let entry = home.join("bin.js");
    fs::write(&entry, "").unwrap();
    command.prefix_args.push(entry.to_str().unwrap().into());
    let spec = Adapter::dsh(home, profile, command)
        .unwrap()
        .into_spec("project".into(), None);
    assert_eq!(spec.args, [entry.to_str().unwrap(), "--profile", "acp"]);
    assert_eq!(spec.env.len(), 2);
    assert_eq!(
        spec.env[0],
        ("DSH_HOME".to_string(), home.to_str().unwrap().to_owned())
    );
    assert_eq!(spec.env[1].0, "PATH");
    assert!(spec.auto_approve_kinds.is_empty());
}

#[test]
fn daemon_acp_prepared_rejects_bypass_modes_before_ready() {
    assert!(check_initial_mode(&json!({"modes":{"currentModeId":"default"}})).is_ok());
    for response in [
        json!({"modes":{"currentModeId":"bypassPermissions"}}),
        json!({"configOptions":[{"id":"mode","currentValue":"bypassPermissions"}]}),
        json!({"configOptions":[{"configId":"permission-mode","currentValue":"acceptEdits"}]}),
    ] {
        assert_eq!(
            check_initial_mode(&response).unwrap_err().code(),
            Some("ACP_DESKTOP_REQUIRED")
        );
    }
}

// Like the daemon ACP tests, only a temporary Python JSON-RPC fixture is
// started. The fixture is never resolved through the real engine registry.
fn fixture(config: &Path, id: &'static str, login_required: bool) -> PreparedEngine {
    let program = r#"
import json,sys
def respond(**args):
 print(json.dumps(dict(jsonrpc='2.0',id=req['id'],**args)),flush=True)
pending=None
for line in sys.stdin:
 req=json.loads(line)
 if req.get('method')=='session/cancel' and pending is not None:
  print(json.dumps(dict(jsonrpc='2.0',id=pending,result=dict(stopReason='cancelled'))),flush=True)
  pending=None
 if 'id' not in req: continue
 method=req['method']
 if method=='initialize':
  import os,time
  hold=os.environ.get('FIXTURE_HOLD')
  if hold:
   open('initializing','w').close()
   while not os.path.exists(hold): time.sleep(0.02)
  respond(result={'protocolVersion':1,'agentCapabilities':{},'authMethods':[{'id':'fake'}]})
 elif method=='session/new' and sys.argv[1]=='yes':
  respond(error={'code':-32000,'message':'fixture requires login'})
 elif method=='session/new':
  respond(result={'sessionId':'fixture-'+sys.argv[2],'modes':{'currentModeId':'default'}})
 elif method=='session/prompt':
  text=req['params']['prompt'][0]['text']
  with open('received','a') as log: print(text,file=log)
  if text=='wait':
   pending=req['id']
   continue
  if text in ('mode','config'):
   update=({'sessionUpdate':'current_mode_update','currentModeId':'bypassPermissions'} if text=='mode'
    else {'sessionUpdate':'config_option_update','configOptions':[{'category':'mode','currentValue':'auto'}]})
   print(json.dumps(dict(jsonrpc='2.0',method='session/update',params=dict(update=update))),flush=True)
  respond(result={'stopReason':'end_turn'})
 else:
  open('unexpected-request','w').write(method)
  respond(result={})
"#;
    PreparedEngine {
        grant: Grant::new(
            GrantSource {
                path: config.to_owned(),
                effective: std::convert::identity,
            },
            id,
        ),
        adapter: Adapter {
            id,
            command: if cfg!(windows) {
                "python".into()
            } else {
                "python3".into()
            },
            args: vec![
                "-I".into(),
                "-u".into(),
                "-c".into(),
                program.into(),
                if login_required {
                    "yes".into()
                } else {
                    "no".into()
                },
                id.into(),
            ],
            env: vec![],
        },
    }
}

#[tokio::test]
async fn daemon_acp_prepared_cannot_authenticate_or_enable_approvals_after_start() {
    let temp = tempfile::tempdir().unwrap();
    let paths = AppPaths::with_config_dir(temp.path().to_owned(), None);
    let service = AcpChatService::new_daemon(paths.data_dir().join("agent-chats"));
    let cwd = temp.path().to_str().unwrap().to_string();
    let config = temp.path().join("config.toml");
    save_grant(&config, true, true, false);
    for engine in ["claude", "dsh"] {
        let raw = fixture(&config, engine, false)
            .adapter
            .into_spec(cwd.clone(), None);
        let error = service
            .start(Arc::new(NoopEmitter), "raw".into(), raw)
            .await
            .unwrap_err();
        assert_eq!(error.code(), Some("ACP_DESKTOP_REQUIRED"));

        let error = fixture(&config, engine, true)
            .start(&service, &paths, "auth".into(), cwd.clone(), None)
            .await
            .unwrap_err();
        assert_eq!(error.code(), Some("ACP_DESKTOP_REQUIRED"));
        let started = fixture(&config, engine, false)
            .start(&service, &paths, engine.into(), cwd.clone(), None)
            .await
            .unwrap();
        assert!(started.auto_approve_kinds.is_empty());
        for result in [
            service.set_mode(engine, "bypassPermissions".into()).await,
            service
                .set_config_option(engine, "permission-mode".into(), json!("bypassPermissions"))
                .await,
            service.set_auto_approve(engine, vec!["*".into()]).await,
        ] {
            assert_eq!(result.unwrap_err().code(), Some("ACP_DESKTOP_REQUIRED"));
        }
        assert!(service
            .snapshot(engine)
            .await
            .unwrap()
            .auto_approve_kinds
            .is_empty());
        assert!(!temp.path().join("unexpected-request").exists());
        service.stop(engine).await.unwrap();
    }
}

fn blocks(text: &str) -> Vec<Value> {
    vec![json!({"type":"text", "text":text})]
}

#[tokio::test]
async fn daemon_acp_prepared_rechecks_before_spawn_and_each_turn() {
    let temp = tempfile::tempdir().unwrap();
    let paths = AppPaths::with_config_dir(temp.path().to_owned(), None);
    let service = Arc::new(AcpChatService::new_daemon(
        paths.data_dir().join("agent-chats"),
    ));
    let cwd = temp.path().join("project");
    fs::create_dir(&cwd).unwrap();
    let project = cwd.to_str().unwrap().to_owned();
    let config = temp.path().join("config.toml");
    save_grant(&config, true, true, false);
    let adapter = fixture(&config, "claude", false);
    save_grant(&config, true, false, false);
    assert_eq!(
        adapter
            .start(&service, &paths, "held".into(), project.clone(), None)
            .await
            .unwrap_err()
            .code(),
        Some("ACP_DESKTOP_REQUIRED")
    );
    assert!(service.snapshot("held").await.is_none());

    save_grant(&config, true, true, false);
    fixture(&config, "claude", false)
        .start(&service, &paths, "held".into(), project, None)
        .await
        .unwrap();
    let rejected = service
        .prompt_and_wait_with(
            "held",
            blocks("blocked"),
            None,
            UserPrompt::desktop(),
            Some(vec!["*".into()]),
        )
        .await
        .unwrap_err();
    assert_eq!(rejected.code(), Some("ACP_DESKTOP_REQUIRED"));
    for (acp, prepared, redact) in [
        (true, false, false),
        (false, true, false),
        (true, true, true),
    ] {
        save_grant(&config, acp, prepared, redact);
        for origin in ["mobile", "desktop"] {
            let user = UserPrompt::new(Some("rejected".into()), origin);
            let error = service
                .prompt_from("held", blocks("blocked"), user)
                .await
                .unwrap_err();
            assert_eq!(error.code(), Some("ACP_DESKTOP_REQUIRED"));
            assert!(!service.has_prompt("held", "rejected"));
        }
    }
    fs::write(&config, "[").unwrap();
    assert!(service
        .prompt_and_wait("held", blocks("bad file"))
        .await
        .is_err());
    fs::remove_file(&config).unwrap();
    assert!(service.prompt("held", blocks("no file")).await.is_err());
    assert_eq!(
        service.snapshot("held").await.unwrap().phase,
        AcpChatPhase::Ready
    );
    assert!(!cwd.join("received").exists());

    save_grant(&config, true, true, false);
    service.prompt("held", blocks("wait")).await.unwrap();
    save_grant(&config, false, false, false);
    assert!(service.prompt("held", blocks("blocked")).await.is_err());
    assert_eq!(
        service.snapshot("held").await.unwrap().phase,
        AcpChatPhase::Generating
    );
    service.cancel("held").await.unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        while service.snapshot("held").await.unwrap().phase != AcpChatPhase::Ready {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(
        fs::read_to_string(cwd.join("received")).unwrap().trim(),
        "wait"
    );
    service.stop("held").await.unwrap();
}

#[tokio::test]
async fn daemon_acp_prepared_adapter_mode_update_only_blocks_future_turns() {
    let temp = tempfile::tempdir().unwrap();
    let paths = AppPaths::with_config_dir(temp.path().to_owned(), None);
    let service = Arc::new(AcpChatService::new_daemon(
        paths.data_dir().join("agent-chats"),
    ));
    let config = temp.path().join("config.toml");
    save_grant(&config, true, true, false);
    for (engine, update) in [("claude", "mode"), ("dsh", "config")] {
        let cwd = temp.path().join(engine);
        fs::create_dir(&cwd).unwrap();
        fixture(&config, engine, false)
            .start(
                &service,
                &paths,
                engine.into(),
                cwd.to_str().unwrap().into(),
                None,
            )
            .await
            .unwrap();
        assert_eq!(
            service
                .prompt_and_wait(engine, blocks(update))
                .await
                .unwrap(),
            "end_turn"
        );
        let error = service.prompt(engine, blocks("blocked")).await.unwrap_err();
        assert_eq!(error.code(), Some("ACP_DESKTOP_REQUIRED"));
        assert_eq!(
            fs::read_to_string(cwd.join("received")).unwrap().trim(),
            update
        );
        service.stop(engine).await.unwrap();
    }
}

#[test]
fn daemon_acp_prepared_effective_grant_does_not_override_privacy_or_malformed_settings() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("config.toml");
    let source = GrantSource {
        path: path.clone(),
        effective: |mut settings| {
            settings.prepared_engines = true;
            settings
        },
    };
    save_grant(&path, true, false, true);
    assert!(source.read("claude").is_none());
    assert!(source.read("dsh").is_some());
    save_grant(&path, false, true, false);
    assert!(source.read("dsh").is_none());
    fs::write(path, "[").unwrap();
    assert!(source.read("dsh").is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn daemon_acp_prepared_start_counts_as_hosted_work() {
    use crate::services::hosted_work::{HostedWork, HOST_STOPPING};
    let temp = tempfile::tempdir().unwrap();
    let paths = Arc::new(AppPaths::with_config_dir(temp.path().to_owned(), None));
    let service = Arc::new(AcpChatService::new_daemon(
        paths.data_dir().join("agent-chats"),
    ));
    let work = HostedWork::default();
    service.set_hosted_work(work.clone());
    let config = temp.path().join("config.toml");
    save_grant(&config, true, true, false);
    let project = |name: &str| {
        let cwd = temp.path().join(name);
        fs::create_dir(&cwd).unwrap();
        cwd
    };

    // Handshake in progress: the start holds a ticket, shutdown is excluded.
    let held = project("held");
    let release = temp.path().join("release");
    let mut adapter = fixture(&config, "claude", false);
    adapter
        .adapter
        .env
        .push(("FIXTURE_HOLD".into(), release.to_str().unwrap().into()));
    let starting = {
        let (service, paths) = (service.clone(), paths.clone());
        let cwd = held.to_str().unwrap().to_owned();
        tokio::spawn(async move {
            adapter
                .start(&service, &paths, "held".into(), cwd, None)
                .await
        })
    };
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        while !held.join("initializing").exists() {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("fixture reached its handshake");
    assert_eq!(work.inflight(), 1);
    assert!(!work.stop_if_idle(|| true));
    fs::write(&release, "").unwrap();
    starting.await.unwrap().unwrap();
    assert_eq!(work.inflight(), 0);

    // Shutdown began: a prepared start is refused before anything spawns.
    assert!(work.stop_if_idle(|| true));
    let late = project("late");
    let mut adapter = fixture(&config, "dsh", false);
    // Would leave a marker (and continue at once) if it were ever spawned.
    adapter
        .adapter
        .env
        .push(("FIXTURE_HOLD".into(), release.to_str().unwrap().into()));
    let error = adapter
        .start(
            &service,
            &paths,
            "late".into(),
            late.to_str().unwrap().into(),
            None,
        )
        .await
        .unwrap_err();
    assert_eq!(error.code(), Some(HOST_STOPPING));
    assert!(service.snapshot("late").await.is_none());
    assert!(!late.join("initializing").exists());
    service.stop("held").await.unwrap();
}
