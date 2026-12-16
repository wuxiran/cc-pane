use super::*;

const ID: &str = "11111111-aaaa-bbbb-cccc-222222222222";
fn write(dir: &Path, name: &str) -> PathBuf {
    let path = dir.join(name);
    fs::write(&path, b"{}").unwrap();
    path
}

#[test]
fn long_running_and_legacy_configs_are_never_collected_by_age() {
    let dir = tempfile::tempdir().unwrap();
    let local = write(dir.path(), &format!("mcp-{ID}.json"));
    let wsl = write(dir.path(), &format!("wsl-claude-mcp-{ID}.json"));
    collect_at(
        dir.path(),
        "new.json",
        SystemTime::now() + RETIRED_CONFIG_RETENTION * 10,
    );
    assert!(local.exists());
    assert!(wsl.exists());
}

#[test]
fn exit_retains_config_then_gc_collects_after_grace_period() {
    let dir = tempfile::tempdir().unwrap();
    for prefix in ["mcp-", "wsl-claude-mcp-"] {
        let path = write(dir.path(), &format!("{prefix}{ID}.json"));
        retire_config(&path).unwrap();
        collect_retired_configs(dir.path(), "new.json");
        assert!(path.exists(), "PTY exit must preserve a possible handoff");
        collect_at(
            dir.path(),
            "new.json",
            SystemTime::now() + RETIRED_CONFIG_RETENTION * 2,
        );
        assert!(!path.exists());
        assert!(!marker_path(&path).exists());
    }
}

#[test]
fn pi_unrelated_current_and_invalid_markers_are_preserved() {
    let dir = tempfile::tempdir().unwrap();
    let current_name = format!("mcp-{ID}.json");
    for name in [
        format!("mcp-pi-{ID}.json"),
        "mcp-orchestrator.json".into(),
        current_name.clone(),
    ] {
        let path = write(dir.path(), &name);
        fs::write(marker_path(&path), b"cc-panes-claude-retired-v1\n").unwrap();
        collect_at(
            dir.path(),
            &current_name,
            SystemTime::now() + RETIRED_CONFIG_RETENTION * 2,
        );
        assert!(path.exists());
    }
    let invalid = write(dir.path(), &format!("wsl-claude-mcp-{ID}.json"));
    fs::write(marker_path(&invalid), b"invalid").unwrap();
    collect_at(
        dir.path(),
        &current_name,
        SystemTime::now() + RETIRED_CONFIG_RETENTION * 2,
    );
    assert!(invalid.exists());
}

#[test]
fn republishing_clears_retirement_and_repeated_exit_does_not_extend_it() {
    let dir = tempfile::tempdir().unwrap();
    let path = write(dir.path(), &format!("mcp-{ID}.json"));
    retire_config(&path).unwrap();
    let marker = marker_path(&path);
    let old = SystemTime::now() - RETIRED_CONFIG_RETENTION * 2;
    fs::OpenOptions::new()
        .write(true)
        .open(&marker)
        .unwrap()
        .set_modified(old)
        .unwrap();
    retire_config(&path).unwrap();
    assert!(
        fs::metadata(&marker).unwrap().modified().unwrap()
            < SystemTime::now() - RETIRED_CONFIG_RETENTION
    );
    prepare_config(&path).unwrap();
    collect_retired_configs(dir.path(), "new.json");
    assert!(path.exists());
    assert!(!marker.exists());
}
