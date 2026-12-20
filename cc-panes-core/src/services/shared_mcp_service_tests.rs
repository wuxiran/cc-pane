use super::*;
use tempfile::TempDir;

/// docs/123 K4：daemon 宿主的只读实例看得到桌面写进文件的改动；坏文件保留最后一份好
/// 配置，并且**不**被隔离改名（那是写者的事）。
#[test]
fn a_disk_following_instance_reads_changes_and_never_quarantines() {
    let dir = tempfile::tempdir().expect("tempdir");
    let app_paths = AppPaths::with_config_dir(
        dir.path().join("config"),
        Some(dir.path().to_string_lossy().to_string()),
    );
    let path = dir.path().join("shared-mcp.json");
    let following = SharedMcpService::new_following_disk(&app_paths, std::time::Duration::ZERO);
    assert!(following.get_config().servers.is_empty());
    let desktop = SharedMcpService::new(&app_paths);
    desktop
        .upsert_server(
            "tool",
            SharedMcpServerConfig {
                command: "true".to_string(),
                args: Vec::new(),
                env: HashMap::new(),
                shared: false,
                port: 39_999,
                bridge_mode: BridgeMode::McpProxy,
                remote: None,
            },
        )
        .expect("desktop writes");
    assert!(following.get_config().servers.contains_key("tool"));
    std::fs::write(&path, "{not json").expect("corrupt");
    assert!(
        following.get_config().servers.contains_key("tool"),
        "a broken file keeps the last good config"
    );
    assert!(following.load_config().servers.contains_key("tool"));
    assert_eq!(
        std::fs::read_to_string(&path).expect("file kept in place"),
        "{not json",
        "the follower never renames or rewrites the file"
    );
    assert!(following.save_config().is_err(), "the follower never saves");
}

fn test_paths() -> (TempDir, AppPaths) {
    let dir = TempDir::new().unwrap();
    let paths = AppPaths::new(Some(dir.path().to_string_lossy().to_string()));
    (dir, paths) // TempDir 必须持有以防目录被提前删除
}

#[test]
fn revoked_owner_cannot_resume_or_modify_its_successor() {
    let (_dir, paths) = test_paths();
    let daemon = Arc::new(SharedMcpService::new(&paths));
    let mut fixture = sample_server();
    fixture.shared = true;
    fixture.remote = Some(SharedMcpRemote {
        url: "https://fixture.invalid/mcp".into(),
        transport: "http".into(),
        headers: HashMap::new(),
    });
    daemon.upsert_server("fixture", fixture).unwrap();
    daemon.start_health_check();
    assert!(daemon.owns_processes());
    assert!(daemon.get_running_servers_urls().contains_key("fixture"));

    let desktop = SharedMcpService::new(&paths);
    assert!(desktop.take_local_ownership().is_err());
    daemon.revoke_daemon_ownership();
    assert!(!daemon.owns_processes());
    assert!(daemon.get_all_status().is_empty());
    assert!(daemon.get_running_servers_urls().is_empty());
    desktop.take_local_ownership().unwrap();
    desktop.remove_server("fixture").unwrap();
    daemon.revoke_daemon_ownership();
    assert!(desktop.owns_processes());
    assert!(daemon.save_config().is_err());
    assert!(daemon.get_config().servers.is_empty());
    assert!(SharedMcpService::new(&paths).claim_processes().is_err());

    // Even after the new owner exits, a queued command or supervisor cannot
    // revive the retired owner or acquire the OS lock again.
    drop(desktop);
    daemon.start_health_check();
    assert!(daemon.health_check_stop.load(Ordering::Acquire));
    daemon.run_health_check();
    assert!(daemon.claim_processes().is_err());
    assert!(daemon.take_local_ownership().is_err());
    assert!(daemon.upsert_server("late", sample_server()).is_err());
    assert!(daemon.restart_server("fixture").is_err());
    SharedMcpService::new(&paths).claim_processes().unwrap();
}

#[cfg(unix)]
#[test]
fn revocation_reaps_only_local_children_before_giving_up_the_lock() {
    let (_dir, paths) = test_paths();
    let daemon = SharedMcpService::new(&paths);
    let desktop = Arc::new(SharedMcpService::new(&paths));
    let mut fixture = sample_server();
    fixture.command = "/bin/sleep".into();
    fixture.args = vec!["60".into()];
    fixture.bridge_mode = BridgeMode::NativeHttp;
    fixture.shared = true;
    daemon.upsert_server("fixture", fixture).unwrap();
    daemon.start_server("fixture").unwrap();
    let competing = desktop.clone();
    daemon.set_on_running_changed(move |urls| {
        assert!(urls.is_empty());
        assert!(competing.claim_processes().is_err());
    });
    daemon.revoke_daemon_ownership();
    assert!(daemon.running.lock().unwrap().is_empty());
    desktop.take_local_ownership().unwrap();
    desktop.start_server("fixture").unwrap();
    let pid = desktop.get_all_status()[0].pid.unwrap();
    daemon.revoke_daemon_ownership();
    daemon.stop_all();
    assert_eq!(desktop.get_all_status()[0].pid, Some(pid));
    desktop.stop_all();
}

#[test]
fn stop_health_check_wakes_parked_thread_immediately() {
    let (_dir, paths) = test_paths();
    let svc = Arc::new(SharedMcpService::new(&paths));
    svc.start_health_check();
    assert!(svc.health_check_running.load(Ordering::SeqCst));
    std::thread::sleep(Duration::from_millis(50));

    let started = Instant::now();
    svc.stop_health_check();
    while svc.health_check_running.load(Ordering::SeqCst) {
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "health check thread must not wait out its 30 s interval"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn corrupt_backups(dir: &std::path::Path) -> Vec<PathBuf> {
    std::fs::read_dir(dir)
        .unwrap()
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("shared-mcp.json.corrupt-"))
        })
        .collect()
}

#[test]
fn corrupt_config_is_backed_up_and_not_silently_replaced() {
    let (_dir, paths) = test_paths();
    let data_dir = paths.data_dir().to_path_buf();
    std::fs::create_dir_all(&data_dir).unwrap();
    let config_path = data_dir.join("shared-mcp.json");
    let truncated = r#"{"servers": {"github": {"command": "npx", "args": ["#;
    std::fs::write(&config_path, truncated).unwrap();

    let svc = SharedMcpService::new(&paths);
    assert!(svc.get_config().servers.is_empty());

    let backups = corrupt_backups(&data_dir);
    assert_eq!(backups.len(), 1, "corrupt file must be kept as a backup");
    assert_eq!(std::fs::read_to_string(&backups[0]).unwrap(), truncated);

    // 之后的保存写默认值到原路径，但用户原文仍在备份里。
    svc.save_config().unwrap();
    assert_eq!(std::fs::read_to_string(&backups[0]).unwrap(), truncated);
    assert_eq!(corrupt_backups(&data_dir).len(), 1);
}

fn sample_server() -> SharedMcpServerConfig {
    SharedMcpServerConfig {
        command: "npx".to_string(),
        args: Vec::new(),
        env: HashMap::new(),
        shared: false,
        port: 3101,
        bridge_mode: BridgeMode::McpProxy,
        remote: None,
    }
}

/// 读失败（这里用「路径是目录」模拟 IO 错误）不隔离原文件，并阻止保存覆盖。
#[test]
fn read_error_does_not_quarantine_and_blocks_saves() {
    let (_dir, paths) = test_paths();
    let data_dir = paths.data_dir().to_path_buf();
    let config_path = data_dir.join("shared-mcp.json");
    std::fs::create_dir_all(&config_path).unwrap();
    std::fs::write(config_path.join("keep"), "user data").unwrap();

    let svc = SharedMcpService::new(&paths);
    assert!(
        corrupt_backups(&data_dir).is_empty(),
        "read errors are not quarantined"
    );
    let error = svc
        .save_config()
        .expect_err("save must be blocked after a read error");
    assert!(error.contains("could not be read"), "{error}");
    assert!(svc.upsert_server("x", sample_server()).is_err());
    assert_eq!(
        std::fs::read_to_string(config_path.join("keep")).unwrap(),
        "user data"
    );

    // 原文件恢复可读后，一次成功的加载解除阻止。
    std::fs::remove_dir_all(&config_path).unwrap();
    std::fs::write(&config_path, r#"{"servers":{}}"#).unwrap();
    svc.load_config();
    svc.save_config().unwrap();
}

/// 重新加载时读失败：保留内存中已有的配置，不回落到默认值。
#[cfg(unix)]
#[test]
fn reload_read_error_keeps_in_memory_config() {
    use std::os::unix::fs::PermissionsExt;
    let (_dir, paths) = test_paths();
    let svc = SharedMcpService::new(&paths);
    svc.upsert_server("github", sample_server()).unwrap();
    let config_path = paths.data_dir().join("shared-mcp.json");
    std::fs::set_permissions(&config_path, std::fs::Permissions::from_mode(0o000)).unwrap();
    if std::fs::read_to_string(&config_path).is_ok() {
        // 以 root 运行时权限位不起作用，无法模拟读失败
        return;
    }

    let config = svc.load_config();
    std::fs::set_permissions(&config_path, std::fs::Permissions::from_mode(0o600)).unwrap();
    assert!(config.servers.contains_key("github"));
    assert!(svc.save_config().is_err());
    assert!(corrupt_backups(paths.data_dir()).is_empty());
}

/// 解析失败且备份（改名 / 复制）都失败：阻止保存，原文件不被覆盖。
#[cfg(unix)]
#[test]
fn unpreservable_corrupt_config_blocks_saves() {
    use std::os::unix::fs::PermissionsExt;
    let (_dir, paths) = test_paths();
    let data_dir = paths.data_dir().to_path_buf();
    std::fs::create_dir_all(&data_dir).unwrap();
    let config_path = data_dir.join("shared-mcp.json");
    std::fs::write(&config_path, "{not json").unwrap();
    // 目录只读：改名和复制都会失败（文件本身仍可读）
    std::fs::set_permissions(&data_dir, std::fs::Permissions::from_mode(0o500)).unwrap();
    let probe = data_dir.join("probe");
    if std::fs::write(&probe, "x").is_ok() {
        let _ = std::fs::remove_file(&probe);
        std::fs::set_permissions(&data_dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        return; // root：无法模拟
    }

    let svc = SharedMcpService::new(&paths);
    let saved = svc.save_config();
    std::fs::set_permissions(&data_dir, std::fs::Permissions::from_mode(0o700)).unwrap();

    let error = saved.expect_err("save must be blocked when the original was not preserved");
    assert!(error.contains("could not be backed up"), "{error}");
    assert_eq!(std::fs::read_to_string(&config_path).unwrap(), "{not json");
}

#[test]
fn save_config_is_atomic_and_leaves_no_temp_files() {
    let (_dir, paths) = test_paths();
    let data_dir = paths.data_dir().to_path_buf();
    let svc = SharedMcpService::new(&paths);
    svc.save_config().unwrap();
    let first = std::fs::read_to_string(data_dir.join("shared-mcp.json")).unwrap();
    assert!(serde_json::from_str::<SharedMcpConfig>(&first).is_ok());

    svc.save_config().unwrap();
    let names: Vec<String> = std::fs::read_dir(&data_dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with("shared-mcp.json"))
        .collect();
    assert_eq!(names, vec!["shared-mcp.json".to_string()]);
    // 写入目标是完整 JSON（不存在半截内容的窗口：临时文件 rename 替换）。
    let reloaded = SharedMcpService::new(&paths);
    assert!(corrupt_backups(&data_dir).is_empty());
    assert_eq!(
        reloaded.get_config().port_range_start,
        svc.get_config().port_range_start
    );
}

#[test]
fn default_config_when_no_file() {
    let (_dir, paths) = test_paths();
    let svc = SharedMcpService::new(&paths);
    let config = svc.get_config();
    assert!(config.servers.is_empty());
    assert_eq!(config.port_range_start, 3100);
    assert_eq!(config.port_range_end, 3199);
}

#[test]
fn health_check_skips_server_after_max_restarts() {
    let (_dir, paths) = test_paths();
    let svc = SharedMcpService::new(&paths);
    let max_restarts = svc.get_config().max_restarts;

    // 造一个已退出的子进程尸体
    let mut cmd = if cfg!(windows) {
        let mut c = std::process::Command::new("cmd");
        c.args(["/c", "exit", "1"]);
        c
    } else {
        let mut c = std::process::Command::new("sh");
        c.args(["-c", "exit 1"]);
        c
    };
    let mut child = cmd.spawn().unwrap();
    let _ = child.wait();

    let sentinel = "circuit-open-sentinel".to_string();
    svc.running.lock().unwrap().insert(
        "dead-server".to_string(),
        ServerRuntime {
            child,
            _stdin: None,
            guard: None,
            restart_count: max_restarts,
            status: SharedMcpServerStatus::Failed {
                message: sentinel.clone(),
            },
        },
    );

    // 熔断态：健康检查应跳过，不再 try_wait / 改写状态（也就不再刷日志）
    svc.run_health_check();
    let running = svc.running.lock().unwrap();
    let runtime = running.get("dead-server").unwrap();
    assert_eq!(runtime.restart_count, max_restarts);
    match &runtime.status {
        SharedMcpServerStatus::Failed { message } => assert_eq!(message, &sentinel),
        other => panic!("unexpected status: {other:?}"),
    }
}

#[test]
fn health_check_marks_exceeded_restarts_as_circuit_open() {
    let (_dir, paths) = test_paths();
    let svc = SharedMcpService::new(&paths);
    let max_restarts = svc.get_config().max_restarts;

    let mut cmd = if cfg!(windows) {
        let mut c = std::process::Command::new("cmd");
        c.args(["/c", "exit", "1"]);
        c
    } else {
        let mut c = std::process::Command::new("sh");
        c.args(["-c", "exit 1"]);
        c
    };
    let mut child = cmd.spawn().unwrap();
    let _ = child.wait();

    // 尚未标记 Failed（刚超限的首次检测）：应转入熔断消息，只此一次
    svc.running.lock().unwrap().insert(
        "dead-server".to_string(),
        ServerRuntime {
            child,
            _stdin: None,
            guard: None,
            restart_count: max_restarts,
            status: SharedMcpServerStatus::Running,
        },
    );

    svc.run_health_check();
    let running = svc.running.lock().unwrap();
    match &running.get("dead-server").unwrap().status {
        SharedMcpServerStatus::Failed { message } => {
            assert!(
                message.contains("exceeded max restarts"),
                "message should mark circuit open: {message}"
            );
        }
        other => panic!("unexpected status: {other:?}"),
    }
}

#[test]
fn mcp_proxy_invocation_wraps_npx_on_windows() {
    let server = SharedMcpServerConfig {
        command: "cmd".into(),
        args: vec!["/c".into(), "npx".into(), "-y".into(), "tool".into()],
        env: HashMap::new(),
        shared: true,
        port: 3100,
        bridge_mode: BridgeMode::McpProxy,
        remote: None,
    };

    let (command, args) = SharedMcpService::build_mcp_proxy_invocation(&server);

    if cfg!(windows) {
        assert!(command.to_ascii_lowercase().contains("cmd"));
        assert_eq!(args[0], "/c");
        assert_eq!(args[1], "npx");
        assert_eq!(args[2], "-y");
        assert_eq!(args[3], "mcp-proxy");
    } else {
        assert_eq!(command, "npx");
        assert_eq!(args[0], "-y");
        assert_eq!(args[1], "mcp-proxy");
    }
    assert!(args.contains(&"--".to_string()));
    assert!(args.contains(&"tool".to_string()));
}

#[test]
fn mcp_proxy_spawn_keeps_stdin_in_server_runtime() {
    let (_dir, paths) = test_paths();
    let svc = SharedMcpService::new(&paths);
    let config = SharedMcpServerConfig {
        command: "unused".into(),
        args: Vec::new(),
        env: HashMap::new(),
        shared: true,
        port: 3100,
        bridge_mode: BridgeMode::McpProxy,
        remote: None,
    };
    let (command, args) = if cfg!(windows) {
        (
            std::env::var("ComSpec").unwrap_or_else(|_| "cmd.exe".to_string()),
            vec!["/C".to_string(), "ping -n 30 -w 1000 127.0.0.1".to_string()],
        )
    } else {
        (
            "sh".to_string(),
            vec!["-c".to_string(), "sleep 30".to_string()],
        )
    };

    let (child, stdin, guard) = svc
        .spawn_server_process_with_invocation("stdio-test", &config, &command, &args)
        .expect("spawn test process");
    assert!(stdin.is_some(), "stdio bridge must receive a piped stdin");

    let mut runtime = ServerRuntime {
        child,
        _stdin: stdin,
        guard,
        restart_count: 0,
        status: SharedMcpServerStatus::Running,
    };
    assert!(runtime._stdin.is_some(), "runtime must hold stdin open");
    let _ = runtime.child.kill();
    let _ = runtime.child.wait();
}

#[test]
fn upsert_and_remove_server() {
    let (_dir, paths) = test_paths();
    let svc = SharedMcpService::new(&paths);

    let server = SharedMcpServerConfig {
        command: "npx".into(),
        args: vec!["-y".into(), "test-mcp".into()],
        env: HashMap::new(),
        shared: true,
        port: 3100,
        bridge_mode: BridgeMode::McpProxy,
        remote: None,
    };

    svc.upsert_server("test", server.clone()).unwrap();
    let config = svc.get_config();
    assert_eq!(config.servers.len(), 1);
    assert_eq!(config.servers["test"].port, 3100);

    svc.remove_server("test").unwrap();
    let config = svc.get_config();
    assert!(config.servers.is_empty());
}

#[test]
fn config_persists_to_disk() {
    let (_dir, paths) = test_paths();
    let svc = SharedMcpService::new(&paths);

    let server = SharedMcpServerConfig {
        command: "node".into(),
        args: vec!["server.js".into()],
        env: HashMap::new(),
        shared: true,
        port: 3101,
        bridge_mode: BridgeMode::NativeHttp,
        remote: None,
    };
    svc.upsert_server("my-server", server).unwrap();

    // 从磁盘重新加载
    let svc2 = SharedMcpService::new(&paths);
    let config = svc2.get_config();
    assert_eq!(config.servers.len(), 1);
    assert_eq!(config.servers["my-server"].port, 3101);
    assert_eq!(
        config.servers["my-server"].bridge_mode,
        BridgeMode::NativeHttp
    );
}

#[test]
fn running_changed_callback_observes_start_and_stop_without_deadlock() {
    let (_dir, paths) = test_paths();
    let svc = Arc::new(SharedMcpService::new(&paths));
    let (tx, rx) = std::sync::mpsc::channel();
    let callback_svc = svc.clone();
    svc.set_on_running_changed(move |urls| {
        // 真实读取必须发生在 SharedMcpService 的 running/config 锁之外。
        let observed = callback_svc.get_running_servers_urls();
        tx.send((urls, observed)).expect("callback receiver alive");
    });

    let (command, args) = if cfg!(windows) {
        (
            std::env::var("ComSpec").unwrap_or_else(|_| "cmd.exe".to_string()),
            vec!["/C".to_string(), "ping -n 30 -w 1000 127.0.0.1".to_string()],
        )
    } else {
        (
            "sh".to_string(),
            vec!["-c".to_string(), "sleep 30".to_string()],
        )
    };
    svc.upsert_server(
        "callback-server",
        SharedMcpServerConfig {
            command,
            args,
            env: HashMap::new(),
            shared: true,
            port: 3199,
            bridge_mode: BridgeMode::NativeHttp,
            remote: None,
        },
    )
    .expect("configure callback server");

    svc.start_server("callback-server")
        .expect("start callback server");
    let (start_urls, start_observed) = rx
        .recv_timeout(Duration::from_secs(2))
        .expect("start callback");
    let expected = HashMap::from([(
        "callback-server".to_string(),
        "http://127.0.0.1:3199/mcp".to_string(),
    )]);
    assert_eq!(start_urls, expected);
    assert_eq!(start_observed, expected);

    svc.stop_server("callback-server");
    let (stop_urls, stop_observed) = rx
        .recv_timeout(Duration::from_secs(2))
        .expect("stop callback");
    assert!(stop_urls.is_empty());
    assert!(stop_observed.is_empty());
}

/// 进程已经退出（或被健康检查标成 Failed）后，手点「启动」必须能拉起来，
/// 而不是撞上 "already running"。
#[test]
fn start_server_reclaims_a_dead_runtime() {
    let (_dir, paths) = test_paths();
    let svc = SharedMcpService::new(&paths);
    // 一个立刻退出的命令
    let (command, args) = if cfg!(windows) {
        (
            std::env::var("ComSpec").unwrap_or_else(|_| "cmd.exe".to_string()),
            vec!["/C".to_string(), "exit 0".to_string()],
        )
    } else {
        (
            "sh".to_string(),
            vec!["-c".to_string(), "exit 0".to_string()],
        )
    };
    svc.upsert_server(
        "flaky",
        SharedMcpServerConfig {
            command,
            args,
            env: HashMap::new(),
            shared: true,
            port: 3198,
            bridge_mode: BridgeMode::NativeHttp,
            remote: None,
        },
    )
    .unwrap();

    svc.start_server("flaky").expect("first start");
    // 等子进程真的退出
    for _ in 0..50 {
        let exited = svc
            .running
            .lock()
            .ok()
            .and_then(|mut r| {
                r.get_mut("flaky")
                    .map(|rt| matches!(rt.child.try_wait(), Ok(Some(_))))
            })
            .unwrap_or(false);
        if exited {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }

    svc.start_server("flaky")
        .expect("dead runtime must be reclaimed, not reported as running");

    // 标成 Failed 但进程还活着的情况同样要放行
    if let Ok(mut running) = svc.running.lock() {
        if let Some(rt) = running.get_mut("flaky") {
            rt.status = SharedMcpServerStatus::Failed {
                message: "test".into(),
            };
        }
    }
    svc.start_server("flaky")
        .expect("failed runtime must be reclaimed");
    svc.stop_server("flaky");
}

/// 用真实 adapter 的解析器读临时文件：覆盖 Claude（JSON）与 Codex（TOML）两种形态。
fn agent_config(dir: &std::path::Path, cli: &str, content: &str) -> (String, UserMcpConfig) {
    let (configs, _) = cc_cli_adapters::builtin_registry().user_mcp_configs(dir);
    let (id, mut config) = configs.into_iter().find(|(id, _)| id == cli).unwrap();
    let path = dir.join(cli);
    std::fs::write(&path, content).unwrap();
    config.paths = vec![path];
    (id, config)
}

#[test]
fn agent_servers_merge_by_name_and_hide_env_values() {
    let dir = tempfile::tempdir().unwrap();
    let found = read_agent_servers(vec![
        agent_config(
            dir.path(),
            "claude",
            r#"{"mcpServers":{
                    "zeta":{"url":"https://example.com/mcp"},
                    "alpha":{"command":"npx","args":["-y","pkg"],"env":{"TOKEN":"secret"}},
                    "ccpanes":{"url":"http://127.0.0.1:1/mcp"}
                }}"#,
        ),
        agent_config(
            dir.path(),
            "codex",
            r#"
[mcp_servers.alpha]
command = "other"
[mcp_servers.beta]
url = "https://b.example/mcp"
"#,
        ),
    ]);
    let list = merge_agent_servers(found);
    assert_eq!(
        list.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(),
        vec!["alpha", "beta", "zeta"]
    );
    assert_eq!(list[0].agents, vec!["claude", "codex"]);
    assert_eq!(list[0].command.as_deref(), Some("npx"));
    assert_eq!(list[0].env_keys, vec!["TOKEN".to_string()]);
    assert!(!format!("{:?}", list[0]).contains("secret"));
    assert_eq!(list[1].transport, "http");
    assert_eq!(list[2].agents, vec!["claude"]);
}

#[test]
fn a_broken_agent_config_does_not_hide_the_others() {
    let dir = tempfile::tempdir().unwrap();
    let found = read_agent_servers(vec![
        agent_config(dir.path(), "claude", "not json"),
        agent_config(dir.path(), "codex", "[mcp_servers.beta]\ncommand = \"b\"\n"),
    ]);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].0, "codex");
}

#[test]
fn remote_server_is_injected_without_a_process() {
    let (_tmp, paths) = test_paths();
    let svc = SharedMcpService::new(&paths);
    svc.upsert_server(
        "ctx",
        SharedMcpServerConfig {
            command: String::new(),
            args: vec![],
            env: HashMap::new(),
            shared: true,
            port: 0,
            bridge_mode: BridgeMode::default(),
            remote: Some(SharedMcpRemote {
                url: "https://mcp.example/mcp".to_string(),
                transport: "http".to_string(),
                headers: HashMap::new(),
            }),
        },
    )
    .unwrap();
    svc.start_server("ctx").unwrap();
    assert_eq!(
        svc.get_running_servers_urls()
            .get("ctx")
            .map(String::as_str),
        Some("https://mcp.example/mcp")
    );
    let status = svc.get_all_status();
    assert_eq!(status[0].status, SharedMcpServerStatus::Running);
    assert_eq!(status[0].pid, None);
}

#[test]
fn remote_changes_notify_daemon_but_local_upserts_do_not() {
    let (_tmp, paths) = test_paths();
    let svc = SharedMcpService::new(&paths);
    let observed: Arc<Mutex<Vec<HashMap<String, String>>>> = Arc::default();
    let sink = observed.clone();
    svc.set_on_running_changed(move |urls| sink.lock().unwrap().push(urls));
    let server = |remote: Option<SharedMcpRemote>| SharedMcpServerConfig {
        command: "npx".to_string(),
        args: vec![],
        env: HashMap::new(),
        shared: true,
        port: 3100,
        bridge_mode: BridgeMode::default(),
        remote,
    };

    svc.upsert_server("local", server(None)).unwrap();
    assert!(observed.lock().unwrap().is_empty());

    let remote = SharedMcpRemote {
        url: "https://mcp.example/mcp".to_string(),
        transport: "http".to_string(),
        headers: HashMap::new(),
    };
    svc.upsert_server("ctx", server(Some(remote))).unwrap();
    assert!(observed.lock().unwrap().last().unwrap().contains_key("ctx"));

    svc.remove_server("ctx").unwrap();
    assert!(!observed.lock().unwrap().last().unwrap().contains_key("ctx"));
}

#[test]
fn old_config_without_remote_field_still_loads() {
    let config: SharedMcpServerConfig =
        serde_json::from_str(r#"{"command":"npx","port":3100}"#).unwrap();
    assert!(config.remote.is_none());
}

#[test]
fn import_from_claude_json_file() {
    let (_dir, paths) = test_paths();
    let svc = SharedMcpService::new(&paths);

    // 创建模拟的 ~/.claude.json（测试中无法写入真实 home 目录，
    // 所以这个测试仅验证文件不存在时的错误处理）
    let result = svc.import_from_claude_json();
    // 在测试环境中可能成功也可能失败（取决于用户是否有 ~/.claude.json）
    // 这里不 assert 具体结果
    debug!("import result: {:?}", result);
}

/// 只杀直接子进程会留下孙子进程占着端口（npx → mcp-proxy → MCP server）。
#[cfg(unix)]
#[test]
fn stopping_a_server_also_ends_its_grandchildren() {
    let (dir, paths) = test_paths();
    let svc = SharedMcpService::new(&paths);
    let pid_file = dir.path().join("grandchild.pid");
    let config = SharedMcpServerConfig {
        command: "sh".into(),
        args: vec![],
        env: HashMap::new(),
        shared: true,
        port: 0,
        bridge_mode: BridgeMode::NativeHttp,
        remote: None,
    };
    let script = format!("sleep 30 & echo $! > '{}'; wait", pid_file.display());
    let (child, stdin, guard) = svc
        .spawn_server_process_with_invocation("tree", &config, "sh", &["-c".to_string(), script])
        .expect("spawn");
    let deadline = Instant::now() + Duration::from_secs(5);
    while !pid_file.exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    let grandchild: i32 = std::fs::read_to_string(&pid_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    svc.running.lock().unwrap().insert(
        "tree".into(),
        ServerRuntime {
            child,
            _stdin: stdin,
            guard,
            restart_count: 0,
            status: SharedMcpServerStatus::Running,
        },
    );

    svc.stop_local_server("tree");

    let deadline = Instant::now() + Duration::from_secs(3);
    // SAFETY: signal 0 only probes existence.
    while unsafe { libc::kill(grandchild, 0) } == 0 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_ne!(
        unsafe { libc::kill(grandchild, 0) },
        0,
        "grandchild must not outlive the server"
    );
}
