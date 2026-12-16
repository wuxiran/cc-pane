use super::*;
use crate::utils::AppPaths;
#[cfg(unix)]
use std::sync::Arc;

#[test]
fn one_owner_and_an_offline_client_never_mutates_the_configuration() {
    let tmp = tempfile::tempdir().unwrap();
    let paths = AppPaths::with_config_dir(
        tmp.path().join("config"),
        Some(tmp.path().to_string_lossy().into_owned()),
    );
    let owner = SharedMcpService::new(&paths);
    owner.claim_processes().unwrap();
    let second = SharedMcpService::new(&paths);
    assert!(second.claim_processes().is_err());
    second
        .use_daemon(Box::new(|_| Err("offline".into())))
        .unwrap();
    assert_eq!(second.remove_server("x").unwrap_err(), "offline");
    assert_eq!(second.try_stop_server("x").unwrap_err(), "offline");
    assert!(second.claim_processes().is_err());
    assert!(second.take_local_ownership().is_err());
    assert_eq!(second.try_stop_server("x").unwrap_err(), "offline");
    drop(owner);
    second.take_local_ownership().unwrap();
    assert!(second.owns_processes());
    second.try_stop_server("x").unwrap();
    assert!(SharedMcpService::new(&paths).claim_processes().is_err());
}

#[cfg(unix)]
#[test]
fn desktop_exit_does_not_stop_owned_children_or_start_a_second_copy() {
    let tmp = tempfile::tempdir().unwrap();
    let paths = AppPaths::with_config_dir(
        tmp.path().join("config"),
        Some(tmp.path().to_string_lossy().into_owned()),
    );
    let owner = Arc::new(SharedMcpService::new(&paths));
    let client = SharedMcpService::new(&paths);
    let remote = owner.clone();
    client
        .use_daemon(Box::new(move |op| op.execute(&remote)))
        .unwrap();
    client.upsert_server("fixture",serde_json::from_value(serde_json::json!({
        "command":"/bin/sleep","args":["60"],"shared":true,"port":53521,"bridgeMode":"native-http"
    })).unwrap()).unwrap();
    client.start_server("fixture").unwrap();
    let pid = owner.get_all_status()[0].pid.unwrap();
    assert_eq!(client.get_all_status()[0].pid, Some(pid));
    assert!(client.start_server("fixture").is_err());
    client.stop_all();
    drop(client);
    assert_eq!(owner.get_all_status()[0].pid, Some(pid));
    owner.try_stop_server("fixture").unwrap();
    assert_eq!(
        owner.get_all_status()[0].status,
        SharedMcpServerStatus::Stopped
    );
}
