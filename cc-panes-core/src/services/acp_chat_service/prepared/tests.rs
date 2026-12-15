use super::*;
use serde_json::json;

#[test]
fn daemon_acp_prepared_is_opt_in_and_does_not_skip_privacy_settings() {
    let temp = tempfile::tempdir().unwrap();
    let paths = AppPaths::with_config_dir(temp.path().to_owned(), None);
    let mut settings = AppSettings::default();
    for engine in ["claude", "dsh"] {
        assert!(PreparedEngine::resolve(false, engine, &paths, &settings).is_none());
    }
    settings.privacy.redact_gateway = true;
    assert!(PreparedEngine::resolve(true, "claude", &paths, &settings).is_none());
    assert!(PreparedEngine::resolve(true, "dsh", &paths, &settings).is_none());
    assert!(PreparedEngine::resolve(true, "other", &paths, &settings).is_none());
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
    let spec = PreparedEngine::claude(&node, &entry)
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
    assert!(PreparedEngine::dsh(home, profile, command.clone()).is_none());
    let entry = home.join("bin.js");
    fs::write(&entry, "").unwrap();
    command.prefix_args.push(entry.to_str().unwrap().into());
    let spec = PreparedEngine::dsh(home, profile, command)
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
    ] {
        assert_eq!(
            check_initial_mode(&response).unwrap_err().code(),
            Some("ACP_DESKTOP_REQUIRED")
        );
    }
}

// Like the daemon ACP tests, only a temporary Python JSON-RPC fixture is
// started. The fixture is never resolved through the real engine registry.
fn fixture(id: &'static str, login_required: bool) -> PreparedEngine {
    let program = r#"
import json,sys
def respond(**args):
 print(json.dumps(dict(jsonrpc='2.0',id=req['id'],**args)),flush=True)
for line in sys.stdin:
 req=json.loads(line)
 if 'id' not in req: continue
 method=req['method']
 if method=='initialize':
  respond(result={'protocolVersion':1,'agentCapabilities':{},'authMethods':[{'id':'fake'}]})
 elif method=='session/new' and sys.argv[1]=='yes':
  respond(error={'code':-32000,'message':'fixture requires login'})
 elif method=='session/new':
  respond(result={'sessionId':'fixture-'+sys.argv[2],'modes':{'currentModeId':'default'}})
 else:
  open('unexpected-request','w').write(method)
  respond(result={})
"#;
    PreparedEngine {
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
    }
}

#[tokio::test]
async fn daemon_acp_prepared_cannot_authenticate_or_enable_approvals_after_start() {
    let temp = tempfile::tempdir().unwrap();
    let paths = AppPaths::with_config_dir(temp.path().to_owned(), None);
    let service = AcpChatService::new_daemon(paths.data_dir().join("agent-chats"));
    let cwd = temp.path().to_str().unwrap().to_string();
    for engine in ["claude", "dsh"] {
        let raw = fixture(engine, false).into_spec(cwd.clone(), None);
        let error = service
            .start(Arc::new(NoopEmitter), "raw".into(), raw)
            .await
            .unwrap_err();
        assert_eq!(error.code(), Some("ACP_DESKTOP_REQUIRED"));

        let error = fixture(engine, true)
            .start(&service, &paths, "auth".into(), cwd.clone(), None)
            .await
            .unwrap_err();
        assert_eq!(error.code(), Some("ACP_DESKTOP_REQUIRED"));
        let started = fixture(engine, false)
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
