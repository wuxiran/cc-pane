//! 进程来源 / 流控模式的选择（P10）：本机走 `Local + Park` 且保留 core 的 cwd 闸门。
//! SSH 分支要真连远端，这里不覆盖；它的 `Prespawned + Disabled` 由类型直接写在分支里。

use super::*;

fn local_config(cwd: PathBuf) -> PtyConfig {
    PtyConfig {
        cols: 80,
        rows: 24,
        cwd,
        command: String::new(),
        args: Vec::new(),
        env: HashMap::new(),
        env_remove: Vec::new(),
        resource_policy: SessionResourcePolicy::default(),
        on_job_memory_notify: None,
    }
}

#[test]
fn local_source_parks_and_keeps_config() {
    let (service, dir) = super::super::tests::terminal_service_for_test();
    let ssh = service.ssh_connection_service();
    let (source, flow) =
        session_spawn_source(&ssh, None, None, local_config(dir.path().to_owned()))
            .expect("valid cwd");
    assert_eq!(flow, FlowMode::Park);
    match source {
        SpawnSource::Local(config) => assert_eq!(config.cwd, dir.path()),
        SpawnSource::Prespawned(_) => panic!("local launch must not be prespawned"),
    }
}

#[test]
fn remote_command_without_connection_stays_local() {
    // 与拆分前的 `match (ssh, ssh_remote_command)` 一致：缺连接就是本机。
    let (service, dir) = super::super::tests::terminal_service_for_test();
    let ssh = service.ssh_connection_service();
    let remote = ("true".to_string(), Vec::new());
    let (source, flow) = session_spawn_source(
        &ssh,
        None,
        Some(&remote),
        local_config(dir.path().to_owned()),
    )
    .expect("valid cwd");
    assert_eq!(flow, FlowMode::Park);
    assert!(matches!(source, SpawnSource::Local(_)));
}

#[test]
fn local_source_rejects_missing_cwd_with_error_code() {
    let (service, dir) = super::super::tests::terminal_service_for_test();
    let ssh = service.ssh_connection_service();
    let missing = dir.path().join("missing");
    let error = match session_spawn_source(&ssh, None, None, local_config(missing)) {
        Ok(_) => panic!("missing cwd must fail before the host spawns"),
        Err(error) => error,
    };
    assert!(error.to_string().contains("PATH_NOT_FOUND"));
}
