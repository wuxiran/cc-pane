use super::*;

#[test]
fn explicit_config_dir_is_used_only_when_absolute() {
    let home = if cfg!(windows) {
        PathBuf::from(r"C:\Users\tester")
    } else {
        PathBuf::from("/home/tester")
    };
    let isolated = if cfg!(windows) {
        PathBuf::from(r"D:\acceptance\cc-panes")
    } else {
        PathBuf::from("/isolated/cc-panes")
    };
    assert_eq!(
        resolve_app_config_dir(Some(isolated.clone()), Some(home.clone())),
        isolated
    );
    assert_eq!(
        resolve_app_config_dir(Some(PathBuf::from("relative")), Some(home.clone())),
        home.join(APP_DIR_NAME)
    );
}
use tempfile::TempDir;

fn make_paths(tmp: &TempDir) -> AppPaths {
    AppPaths::new(Some(tmp.path().to_string_lossy().to_string()))
}

#[test]
fn an_explicit_config_dir_never_touches_the_real_one() {
    let tmp = TempDir::new().unwrap();
    let config = tmp.path().join("config");
    let data = tmp.path().join("data");
    let paths = AppPaths::with_config_dir(config.clone(), Some(data.to_string_lossy().to_string()));
    assert_eq!(paths.default_data_dir(), config.as_path());
    assert_eq!(paths.data_dir(), data.as_path());
    assert!(config.is_dir() && data.is_dir());
    assert!(paths.workspaces_dir().starts_with(&data));
}

#[test]
fn custom_data_dir_is_used_and_not_default() {
    let tmp = TempDir::new().unwrap();
    let paths = make_paths(&tmp);
    assert_eq!(paths.data_dir(), tmp.path());
    assert!(!paths.is_default());
    assert!(paths.default_data_dir().ends_with(APP_DIR_NAME));
}

#[test]
fn empty_data_dir_falls_back_to_config_dir() {
    let paths = AppPaths::new(Some(String::new()));
    assert!(paths.is_default());
    assert_eq!(paths.data_dir(), paths.default_data_dir());
}

#[test]
fn path_getters_compose_under_data_dir() {
    let tmp = TempDir::new().unwrap();
    let paths = make_paths(&tmp);
    let base = tmp.path();

    assert_eq!(paths.database_path(), base.join("data.db"));
    assert_eq!(paths.providers_path(), base.join("providers.json"));
    assert_eq!(
        paths.launch_profiles_path(),
        base.join("launch-profiles.json")
    );
    assert_eq!(
        paths.quick_commands_path(),
        base.join("quick-commands.json")
    );
    assert_eq!(paths.launch_profiles_dir(), base.join("launch-profiles"));
    assert_eq!(paths.sessions_dir(), base.join("sessions"));
    assert_eq!(
        paths.runtime_sessions_dir(),
        base.join("runtime").join("sessions")
    );
    assert_eq!(
        paths.task_queue_images_dir(),
        base.join("task-queue-images")
    );
    assert_eq!(
        paths.session_output_path("abc"),
        base.join("sessions").join("abc.output")
    );
    assert_eq!(
        paths.workspace_dir("ws"),
        base.join("workspaces").join("ws")
    );
    assert_eq!(
        paths.workspace_snapshot_path("ws", "snap"),
        base.join("workspaces")
            .join("ws")
            .join("snapshots")
            .join("snap")
            .join("snapshot.json")
    );
    assert_eq!(
        paths.shared_mcp_path(),
        base.join("mcp").join("shared-mcp.json")
    );
    assert_eq!(paths.user_skills_dir(), base.join("skills").join("user"));
    assert_eq!(
        paths.builtin_skills_dir(),
        base.join("skills").join("builtin")
    );
    assert_eq!(paths.wallpapers_dir(), base.join("wallpapers"));
}

#[test]
fn new_precreates_control_center_layout() {
    let tmp = TempDir::new().unwrap();
    let paths = make_paths(&tmp);

    assert!(paths.workspaces_dir().is_dir());
    assert!(paths.launch_profiles_dir().is_dir());
    assert!(paths.memory_dir().is_dir());
    assert!(paths.mcp_dir().is_dir());
    assert!(paths.user_skills_dir().is_dir());
    assert!(paths.builtin_skills_dir().is_dir());
    assert!(paths.runtime_sessions_dir().is_dir());
    assert!(paths.task_queue_images_dir().is_dir());
    assert!(paths.wallpapers_dir().is_dir());
}

#[test]
fn memory_db_path_honors_override_and_home_prefix() {
    let tmp = TempDir::new().unwrap();
    let paths = make_paths(&tmp);
    assert_eq!(paths.memory_db_path(None), tmp.path().join("memory.db"));
    assert_eq!(
        paths.memory_db_path(Some("  ")),
        tmp.path().join("memory.db")
    );
    assert_eq!(
        paths.memory_db_path(Some("D:/shared/memory.db")),
        PathBuf::from("D:/shared/memory.db")
    );
    if let Some(home) = dirs::home_dir() {
        assert_eq!(
            paths.memory_db_path(Some("~/.cc-panes/memory.db")),
            home.join(".cc-panes/memory.db")
        );
    }
}

#[test]
fn data_dir_size_sums_nested_files() {
    let tmp = TempDir::new().unwrap();
    let paths = make_paths(&tmp);
    let base_size = paths.data_dir_size();

    std::fs::write(tmp.path().join("a.bin"), vec![0u8; 100]).unwrap();
    let nested = tmp.path().join("nested");
    std::fs::create_dir_all(&nested).unwrap();
    std::fs::write(nested.join("b.bin"), vec![0u8; 50]).unwrap();

    assert_eq!(paths.data_dir_size(), base_size + 150);
}

#[test]
fn dir_size_returns_zero_for_missing_dir() {
    let tmp = TempDir::new().unwrap();
    assert_eq!(dir_size(&tmp.path().join("missing")), 0);
}

#[test]
fn extract_bundled_claude_config_noop_without_bundle() {
    let data_tmp = TempDir::new().unwrap();
    let resource_tmp = TempDir::new().unwrap();
    let paths = make_paths(&data_tmp);

    paths.extract_bundled_claude_config(resource_tmp.path());
    assert!(!data_tmp.path().join(".claude").exists());
    assert!(!data_tmp.path().join("CLAUDE.md").exists());
}

#[test]
fn extract_bundled_claude_config_copies_and_cleans_stale() {
    let data_tmp = TempDir::new().unwrap();
    let resource_tmp = TempDir::new().unwrap();
    let paths = make_paths(&data_tmp);

    // 构造 bundle：commands/ccbook + agents + CLAUDE.md
    let bundle = resource_tmp.path().join("resources").join("claude-bundle");
    let src_commands = bundle.join(".claude").join("commands").join("ccbook");
    let src_agents = bundle.join(".claude").join("agents");
    std::fs::create_dir_all(&src_commands).unwrap();
    std::fs::create_dir_all(&src_agents).unwrap();
    std::fs::write(src_commands.join("cmd.md"), "command").unwrap();
    std::fs::write(src_agents.join("agent.md"), "agent").unwrap();
    std::fs::write(bundle.join("CLAUDE.md"), "claude md").unwrap();

    // 预置旧版本残留文件，提取时应被清掉
    let dest_commands = data_tmp
        .path()
        .join(".claude")
        .join("commands")
        .join("ccbook");
    std::fs::create_dir_all(&dest_commands).unwrap();
    std::fs::write(dest_commands.join("stale.md"), "stale").unwrap();

    paths.extract_bundled_claude_config(resource_tmp.path());

    assert_eq!(
        std::fs::read_to_string(dest_commands.join("cmd.md")).unwrap(),
        "command"
    );
    assert!(!dest_commands.join("stale.md").exists(), "旧文件应被清理");
    assert_eq!(
        std::fs::read_to_string(
            data_tmp
                .path()
                .join(".claude")
                .join("agents")
                .join("agent.md")
        )
        .unwrap(),
        "agent"
    );
    assert_eq!(
        std::fs::read_to_string(data_tmp.path().join("CLAUDE.md")).unwrap(),
        "claude md"
    );
}
