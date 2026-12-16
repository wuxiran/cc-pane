use super::*;
use cc_cli_adapters::{ClaudeAdapter, CliToolRegistry};
use std::fs;
use std::sync::Arc;
use tempfile::tempdir;

#[test]
fn project_cleanup_reports_changed_and_unreachable_projects() {
    let dir = tempdir().unwrap();
    let project = dir.path().join("project");
    let settings_path = project.join(".claude").join("settings.local.json");
    fs::create_dir_all(settings_path.parent().unwrap()).unwrap();
    fs::write(
        &settings_path,
        serde_json::to_string_pretty(&serde_json::json!({
            "hooks": {
                "SessionStart": [{
                    "matcher": "startup|resume",
                    "hooks": [{"type": "command", "command": "\"/opt/cc-panes-cli-hook\" session-init"}]
                }]
            }
        }))
        .unwrap(),
    )
    .unwrap();

    let mut registry = CliToolRegistry::new();
    registry.register(Arc::new(ClaudeAdapter::new()));
    let service = UninstallCleanupService::new(Arc::new(registry));
    let mut report = UninstallCleanupReport::default();
    service.cleanup_projects(
        &[
            project.to_string_lossy().to_string(),
            dir.path().join("missing").to_string_lossy().to_string(),
        ],
        &mut report,
    );

    assert_eq!(
        report.cleaned,
        vec![settings_path.to_string_lossy().to_string()]
    );
    assert_eq!(report.skipped.len(), 1);
    assert!(report.skipped[0].contains("missing"));
    assert!(report.failed.is_empty());
}

#[test]
fn wsl_windows_path_joins_unc_root_with_posix_segments() {
    assert_eq!(
        wsl_windows_path("\\\\wsl.localhost\\Ubuntu\\", "/home/dev/.codex"),
        Path::new("\\\\wsl.localhost\\Ubuntu\\home\\dev\\.codex")
    );
    // 根不带尾反斜杠、posix 带重复分隔符也要拼对
    assert_eq!(
        wsl_windows_path("\\\\wsl.localhost\\Ubuntu", "/home//dev/"),
        Path::new("\\\\wsl.localhost\\Ubuntu\\home\\dev")
    );
}

fn builtin_service() -> UninstallCleanupService {
    UninstallCleanupService::new(Arc::new(CliToolRegistry::with_builtin_adapters()))
}

const CODEX_WSL_HOME: ResidueBase = ResidueBase::WslCliHome {
    env: "CODEX_HOME",
    default_dir: ".codex",
};

#[test]
fn wsl_base_script_and_output_round_trip() {
    let service = builtin_service();
    let bases = wsl_bases(
        service
            .residues(ResidueScope::Wsl)
            .iter()
            .map(|(_, residue)| residue.base),
    );
    assert_eq!(bases, vec![ResidueBase::Home, CODEX_WSL_HOME]);
    assert_eq!(
        wsl_bases_script(&bases),
        "wslpath -w /; echo $HOME; echo ${CODEX_HOME:-$HOME/.codex}"
    );

    let roots = parse_wsl_bases(
        "\\\\wsl.localhost\\Ubuntu\\\r\n/home/dev\r\n/opt/codex\r\n",
        &bases,
    )
    .unwrap();
    assert_eq!(
        roots,
        vec![
            (
                ResidueBase::Home,
                PathBuf::from("\\\\wsl.localhost\\Ubuntu\\home\\dev")
            ),
            (
                CODEX_WSL_HOME,
                PathBuf::from("\\\\wsl.localhost\\Ubuntu\\opt\\codex")
            ),
        ]
    );
    for broken in [
        "",
        "/\n/home/dev\n/opt/codex",
        "\\\\wsl.localhost\\Ubuntu\\\n/home/dev",
        "\\\\wsl.localhost\\Ubuntu\\\n/home/dev\nrelative",
    ] {
        assert_eq!(parse_wsl_bases(broken, &bases), None, "{broken:?}");
    }
}

/// 用临时目录模拟发行版主目录：每种残留只删 CC-Panes 的部分，用户内容原样保留。
#[test]
fn wsl_residues_leave_user_content_alone() {
    let home = tempdir().unwrap();
    let root = home.path();
    for dir in [
        ".codex/skills/ccpanes-launch",
        ".codex/skills/my-skill",
        ".claude/commands/ccpanes",
        ".claude/commands/mine",
    ] {
        fs::create_dir_all(join_residue(root, dir)).unwrap();
    }
    let config = root.join(".codex").join("config.toml");
    let user_config = "[projects.\"/home/dev/app\"]\ntrust_level = \"trusted\"\n";
    fs::write(&config, user_config).unwrap();

    let mut report = UninstallCleanupReport::default();
    for (adapter, residue) in builtin_service().residues(ResidueScope::Wsl) {
        let base = match residue.base {
            ResidueBase::Home => root.to_path_buf(),
            ResidueBase::WslCliHome { default_dir, .. } => root.join(default_dir),
        };
        builtin_service().cleanup_residue(
            adapter.as_ref(),
            residue.kind,
            &join_residue(&base, residue.path),
            &mut report,
        );
    }

    assert!(report.failed.is_empty(), "{:?}", report.failed);
    assert_eq!(report.cleaned.len(), 2, "{:?}", report.cleaned);
    assert!(!join_residue(root, ".codex/skills/ccpanes-launch").exists());
    assert!(!join_residue(root, ".claude/commands/ccpanes").exists());
    assert!(join_residue(root, ".codex/skills/my-skill").is_dir());
    assert!(join_residue(root, ".claude/commands/mine").is_dir());
    assert_eq!(fs::read_to_string(&config).unwrap(), user_config);
}

/// `config.toml.bak` 没有归属登记（旧版本写的，或用户自己的）时保留并在报告里点名；
/// 只有名字带 ccpanes 的那份按名字删。
#[test]
fn host_residues_keep_backups_that_are_not_provably_ours() {
    let home = tempdir().unwrap();
    let data = tempdir().unwrap();
    let unconfirmed = [".codex/config.toml.bak", ".grok/config.toml.bak"];
    let kept = [
        ".claude.json",
        ".codex/config.toml",
        ".codex/config.toml.bak-1700000000",
        ".grok/config.toml",
        ".cursor/mcp.json.bak",
    ];
    for file in [".claude.json.ccpanes.bak"]
        .iter()
        .chain(&unconfirmed)
        .chain(&kept)
    {
        let path = join_residue(home.path(), file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "x").unwrap();
    }

    for service in [
        builtin_service(),
        builtin_service().with_data_dir(data.path().to_path_buf()),
    ] {
        let claude_backup = home.path().join(".claude.json.ccpanes.bak");
        fs::write(&claude_backup, "x").unwrap();
        let mut report = UninstallCleanupReport::default();
        service.cleanup_host_residues(Some(home.path()), &mut report);

        assert_eq!(report.cleaned, [claude_backup.to_string_lossy()]);
        assert!(!claude_backup.exists());
        assert!(report.failed.is_empty());
        assert_eq!(report.skipped.len(), unconfirmed.len());
        for file in unconfirmed {
            let path = join_residue(home.path(), file);
            let display = path.to_string_lossy().into_owned();
            assert!(report.skipped.iter().any(|item| item.starts_with(&display)));
        }
        for file in unconfirmed.iter().chain(&kept) {
            assert!(join_residue(home.path(), file).is_file(), "{file}");
        }
    }

    let mut report = UninstallCleanupReport::default();
    builtin_service().cleanup_host_residues(None, &mut report);
    assert_eq!(report.failed.len(), 1);
}

/// 登记过且没动过的备份删掉；登记过但用户后来改过的保留并点名。
#[test]
fn recorded_backups_are_removed_only_while_unchanged() {
    let home = tempdir().unwrap();
    let data = tempdir().unwrap();
    for dir in [".codex", ".grok"] {
        let config = home.path().join(dir).join("config.toml");
        fs::create_dir_all(config.parent().unwrap()).unwrap();
        fs::write(&config, "model = \"x\"\n").unwrap();
        cc_cli_adapters::config_backup::back_up_once(
            &config,
            &config.with_file_name("config.toml.bak"),
            Some(data.path()),
        )
        .unwrap();
    }
    let untouched = join_residue(home.path(), ".codex/config.toml.bak");
    let edited = join_residue(home.path(), ".grok/config.toml.bak");
    fs::write(&edited, "# mine\n").unwrap();

    let mut report = UninstallCleanupReport::default();
    builtin_service()
        .with_data_dir(data.path().to_path_buf())
        .cleanup_host_residues(Some(home.path()), &mut report);

    assert_eq!(report.cleaned, [untouched.to_string_lossy()]);
    assert!(!untouched.exists());
    assert_eq!(report.skipped.len(), 1);
    assert!(report.skipped[0].starts_with(&*edited.to_string_lossy()));
    assert_eq!(fs::read_to_string(&edited).unwrap(), "# mine\n");
    assert!(report.failed.is_empty());
}

#[test]
fn invalid_project_config_is_reported_without_overwrite() {
    let dir = tempdir().unwrap();
    let project = dir.path().join("project");
    let settings_path = project.join(".claude").join("settings.local.json");
    fs::create_dir_all(settings_path.parent().unwrap()).unwrap();
    fs::write(&settings_path, "{not-json").unwrap();

    let mut registry = CliToolRegistry::new();
    registry.register(Arc::new(ClaudeAdapter::new()));
    let service = UninstallCleanupService::new(Arc::new(registry));
    let mut report = UninstallCleanupReport::default();
    service.cleanup_projects(&[project.to_string_lossy().to_string()], &mut report);

    assert!(report.cleaned.is_empty());
    assert_eq!(report.failed.len(), 1);
    assert_eq!(fs::read_to_string(settings_path).unwrap(), "{not-json");
}

/// 审阅 #8：项目清单之外的 agy hooks 缓存（工作空间根）卸载时也清掉。
#[test]
fn recorded_antigravity_cache_dirs_are_cleaned() {
    let data = tempdir().unwrap();
    let workspace = tempdir().unwrap();
    let cache = cc_cli_adapters::antigravity_hooks::project_hooks_cache_path(workspace.path());
    fs::create_dir_all(cache.parent().unwrap()).unwrap();
    fs::write(&cache, "{}").unwrap();
    cc_cli_adapters::antigravity_hooks::record_hook_cache_dir(data.path(), workspace.path());

    let service = UninstallCleanupService::new(Arc::new(CliToolRegistry::new()))
        .with_data_dir(data.path().to_path_buf());
    let mut report = UninstallCleanupReport::default();
    service.cleanup_data_dir_records(&mut report);

    assert_eq!(report.cleaned, vec![cache.to_string_lossy().to_string()]);
    assert!(!cache.exists());
    assert!(report.failed.is_empty());
}
