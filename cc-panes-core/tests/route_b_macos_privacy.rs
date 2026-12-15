//! Route B macOS acceptance with synthetic data only. No system credential
//! backend, permission probes, CLI processes, or network connections.
#![cfg(target_os = "macos")]

use anyhow::Result;
use cc_panes_core::{
    services::{
        account_env_secret_key, account_secret_key, provider_env_secret_key, ProviderSecretBackend,
        ProviderSecretStore, ProviderService, SshCredentialService, MASKED_SECRET,
    },
    utils::AppError,
};
use serde_json::json;
use std::{
    collections::HashMap,
    fs,
    sync::{Arc, Mutex},
};

const PROVIDER: &str = "fixture";
const ACCOUNT: &str = "work";

// Availability is separate from permission to read a particular item. A
// desktop push must bypass get() even if its error would otherwise be ignored.
#[derive(Default)]
struct LockedKeychain {
    reads: Mutex<Vec<String>>,
}

impl ProviderSecretBackend for LockedKeychain {
    fn is_available(&self) -> bool {
        true
    }

    fn get(&self, key: &str) -> Result<Option<String>> {
        self.reads.lock().unwrap().push(key.to_owned());
        anyhow::bail!("simulated interaction unavailable")
    }

    fn set(&self, _: &str, _: &str) -> Result<()> {
        panic!("a follower must not write credentials")
    }

    fn delete(&self, _: &str) -> Result<()> {
        panic!("a follower must not delete credentials")
    }
}

fn follower(dir: &tempfile::TempDir, backend: &Arc<LockedKeychain>) -> ProviderService {
    let file = dir.path().join("providers.json");
    let config = json!({
        "schema_version": 2,
        "providers": [{
            "id": PROVIDER, "name": "Fixture", "providerType": "open_ai",
            "defaultAccountId": ACCOUNT,
            "env": [{"name": "TEAM_TOKEN", "sensitive": true, "storage": "keychain"}],
            "accounts": [{
                "id": ACCOUNT, "name": "Work", "kind": "api_key", "secretStorage": "keychain",
                "env": [{"name": "WORK_TOKEN", "sensitive": true, "storage": "keychain"}]
            }]
        }]
    });
    fs::write(&file, config.to_string()).unwrap();
    ProviderService::follower(
        file,
        Arc::new(ProviderSecretStore::with_backend(backend.clone())),
    )
}

fn pushed() -> HashMap<String, String> {
    HashMap::from([
        (account_secret_key(PROVIDER, ACCOUNT), "fixture-api".into()),
        (
            provider_env_secret_key(PROVIDER, "TEAM_TOKEN"),
            "fixture-team".into(),
        ),
        (
            account_env_secret_key(PROVIDER, ACCOUNT, "WORK_TOKEN"),
            "fixture-work".into(),
        ),
    ])
}

#[test]
fn preview_and_pushed_launch_never_read_keychain_items() {
    let dir = tempfile::tempdir().unwrap();
    let backend = Arc::new(LockedKeychain::default());
    let daemon = follower(&dir, &backend);
    let original = fs::read(daemon.config_path()).unwrap();
    let provider = daemon.get_provider(PROVIDER).unwrap();
    let preview = daemon
        .preview_env(PROVIDER, None, Some("codex"), Default::default())
        .unwrap();
    for name in ["TEAM_TOKEN", "WORK_TOKEN"] {
        let entry = preview.iter().find(|entry| entry.name == name).unwrap();
        assert!(entry.sensitive && entry.value == MASKED_SECRET);
    }
    assert!(backend.reads.lock().unwrap().is_empty());

    daemon.secret_store().set_temporary(pushed());
    let resolved = daemon.resolve_launch_env(&provider, None, "codex").unwrap();
    assert_eq!(resolved.api_key.as_deref(), Some("fixture-api"));
    let env = resolved.custom_env_map();
    assert_eq!(env["TEAM_TOKEN"], "fixture-team");
    assert_eq!(env["WORK_TOKEN"], "fixture-work");
    assert!(backend.reads.lock().unwrap().is_empty());
    assert_eq!(fs::read(daemon.config_path()).unwrap(), original);
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn an_offline_follower_cannot_recover_a_previous_process_push() {
    let dir = tempfile::tempdir().unwrap();
    let backend = Arc::new(LockedKeychain::default());
    let daemon = follower(&dir, &backend);
    daemon.secret_store().set_temporary(pushed());
    let path = daemon.config_path().to_owned();
    drop(daemon);

    // Reopen the very same file without another push. No new fixture is written.
    let next = ProviderService::follower(
        path,
        Arc::new(ProviderSecretStore::with_backend(backend.clone())),
    );
    let provider = next.get_provider(PROVIDER).unwrap();
    let error = next
        .resolve_launch_env(&provider, None, "codex")
        .unwrap_err();
    assert_eq!(
        error.downcast_ref::<AppError>().and_then(AppError::code),
        Some("PROVIDER_SECRET_UNAVAILABLE")
    );
    assert_eq!(
        backend.reads.lock().unwrap().as_slice(),
        &[account_secret_key(PROVIDER, ACCOUNT)]
    );
}

#[test]
fn incomplete_push_cannot_silently_launch_or_retry_locked_items() {
    for missing in pushed().into_keys() {
        let dir = tempfile::tempdir().unwrap();
        let backend = Arc::new(LockedKeychain::default());
        let daemon = follower(&dir, &backend);
        let provider = daemon.get_provider(PROVIDER).unwrap();
        let mut entries = pushed();
        entries.remove(&missing).unwrap();
        daemon.secret_store().set_temporary(entries);
        let error = daemon
            .resolve_launch_env(&provider, None, "codex")
            .unwrap_err();
        assert_eq!(
            error.downcast_ref::<AppError>().and_then(AppError::code),
            Some("PROVIDER_SECRET_UNAVAILABLE")
        );
        assert_eq!(backend.reads.lock().unwrap().as_slice(), &[missing]);
        for value in pushed().values() {
            assert!(!error.to_string().contains(value.as_str()));
        }
    }
}

#[test]
fn ssh_push_is_scoped_to_the_machine_and_the_current_process() {
    let daemon = SshCredentialService::new_memory();
    daemon.store_temporary_password("a", "fixture-host");
    daemon.store_temporary_proxy_password("a", "fixture-proxy");
    assert_eq!(
        daemon.load_connection_password("a").unwrap().as_deref(),
        Some("fixture-host")
    );
    assert_eq!(
        daemon
            .load_connection_proxy_password("a")
            .unwrap()
            .as_deref(),
        Some("fixture-proxy")
    );
    assert!(!daemon.has_password("a").unwrap());
    assert!(!daemon.has_proxy_password("a").unwrap());
    let next = SshCredentialService::new_memory();
    for (service, machine) in [(&daemon, "b"), (&next, "a")] {
        assert!(service.load_connection_password(machine).unwrap().is_none());
        assert!(service
            .load_connection_proxy_password(machine)
            .unwrap()
            .is_none());
    }
}
