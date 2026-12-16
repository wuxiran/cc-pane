use super::*;

fn home() -> PathBuf {
    std::env::temp_dir().join("cc-panes-paths-home")
}

#[test]
fn defaults_to_build_profile_dir_under_home() {
    let resolver = DataDirResolver::new(Some(home()), None, None);
    assert_eq!(resolver.config_dir(), home().join(APP_DIR_NAME));
    assert_eq!(resolver.data_dir(), home().join(APP_DIR_NAME));
    assert_eq!(
        resolver.memory_db_path(),
        home().join(APP_DIR_NAME).join("memory.db")
    );
}

#[test]
fn data_dir_env_wins_over_config_dir() {
    let custom = std::env::temp_dir().join("custom-data");
    let resolver = DataDirResolver::new(
        Some(home()),
        None,
        Some(format!("  {}  ", custom.display())),
    );
    assert_eq!(resolver.data_dir(), custom);
    assert_eq!(resolver.workspaces_dir(), custom.join("workspaces"));
    assert_eq!(resolver.bin_dir(), home().join(APP_DIR_NAME).join("bin"));
}

#[test]
fn blank_data_dir_and_relative_config_dir_are_ignored() {
    let resolver = DataDirResolver::new(
        Some(home()),
        Some(PathBuf::from("relative/dir")),
        Some("   ".to_string()),
    );
    assert_eq!(resolver.config_dir(), home().join(APP_DIR_NAME));
    assert_eq!(resolver.data_dir(), home().join(APP_DIR_NAME));
}

#[test]
fn absolute_config_dir_override_is_used() {
    let config = std::env::temp_dir().join("cc-panes-config");
    let resolver = DataDirResolver::new(Some(home()), Some(config.clone()), None);
    assert_eq!(resolver.config_dir(), config);
    assert_eq!(resolver.data_dir(), config);
}

#[test]
fn dev_and_release_names_differ() {
    assert_ne!(DEV_APP_DIR_NAME, RELEASE_APP_DIR_NAME);
    assert!(APP_DIR_NAME == DEV_APP_DIR_NAME || APP_DIR_NAME == RELEASE_APP_DIR_NAME);
}
