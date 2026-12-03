//! 外部进程改了 launch-profiles.json 后，常驻进程（daemon / web）的读路径要能看到。
use super::*;
use std::fs;

fn profile_json(id: &str, cli: &str, yolo: bool, is_default: bool) -> serde_json::Value {
    serde_json::json!({
        "id": id,
        "name": id,
        "targetTools": [cli],
        "yoloMode": yolo,
        "isDefault": is_default,
        "createdAt": "2026-01-01T00:00:00Z",
        "updatedAt": "2026-01-01T00:00:00Z",
    })
}

fn write_profiles(path: &Path, profiles: Vec<serde_json::Value>) {
    let content = serde_json::to_vec_pretty(&serde_json::json!({ "profiles": profiles })).unwrap();
    crate::utils::atomic_file::write_atomic(path, &content).unwrap();
}

fn service_at(root: &tempfile::TempDir) -> LaunchProfileService {
    let registry = Arc::new(ExternalSkillRegistry::with_roots_for_test(
        Vec::new(),
        root.path().join("plugins"),
    ));
    let mut service = LaunchProfileService::new_with_external_skill_registry(
        root.path().join("launch-profiles.json"),
        registry,
    );
    service.reload_check_interval = Duration::ZERO;
    service
}

#[test]
fn external_edit_is_seen_by_next_resolve() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("launch-profiles.json");
    write_profiles(
        &path,
        vec![profile_json("claude-default", "claude", false, true)],
    );
    let service = service_at(&root);
    assert!(service
        .resolve_launch_profile(None, None, None, Some("antigravity"), None)
        .is_none());

    // 另一个进程（桌面端「运行配置」）新建了 Antigravity 默认 YOLO 配置。
    write_profiles(
        &path,
        vec![
            profile_json("claude-default", "claude", false, true),
            profile_json("agy-default", "antigravity", true, true),
        ],
    );

    let resolved = service
        .resolve_launch_profile(None, None, None, Some("antigravity"), None)
        .expect("daemon must pick up the profile created by the desktop");
    assert_eq!(resolved.id, "agy-default");
    assert!(resolved.yolo_mode);
    assert_eq!(service.list_profiles().len(), 2);
    assert!(service.get_profile("agy-default").is_some());
}

#[test]
fn invalid_json_keeps_last_good_config() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("launch-profiles.json");
    write_profiles(
        &path,
        vec![profile_json("agy-default", "antigravity", true, true)],
    );
    let service = service_at(&root);
    assert_eq!(service.list_profiles().len(), 1);

    fs::write(&path, b"{\"profiles\": [ { \"id\": ").unwrap();
    let profiles = service.list_profiles();
    assert_eq!(profiles.len(), 1);
    assert_eq!(profiles[0].id, "agy-default");

    // 文件被删也保留最后一份好配置。
    fs::remove_file(&path).unwrap();
    assert_eq!(service.list_profiles().len(), 1);

    // 写完整之后照常重载。
    write_profiles(
        &path,
        vec![
            profile_json("agy-default", "antigravity", true, true),
            profile_json("codex-default", "codex", false, true),
        ],
    );
    assert_eq!(service.list_profiles().len(), 2);
}

#[test]
fn unchanged_file_is_not_reloaded() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("launch-profiles.json");
    write_profiles(
        &path,
        vec![profile_json("agy-default", "antigravity", true, true)],
    );
    let service = service_at(&root);

    // 只改内存（模拟"已经解析过"的标记）：文件指纹没变就不该重新读盘覆盖它。
    service.config.lock().unwrap().config.profiles[0].name = "in-memory".to_string();
    assert_eq!(service.list_profiles()[0].name, "in-memory");
    assert_eq!(
        service.get_profile("agy-default").unwrap().name,
        "in-memory"
    );
}

#[test]
fn reload_checks_are_debounced() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("launch-profiles.json");
    write_profiles(
        &path,
        vec![profile_json("claude-default", "claude", false, true)],
    );
    let mut service = service_at(&root);
    service.reload_check_interval = Duration::from_secs(3600);
    assert_eq!(service.list_profiles().len(), 1);

    write_profiles(
        &path,
        vec![
            profile_json("claude-default", "claude", false, true),
            profile_json("agy-default", "antigravity", true, true),
        ],
    );
    // 节流窗口内不 stat。
    assert_eq!(service.list_profiles().len(), 1);

    service.reload_check_interval = Duration::ZERO;
    assert_eq!(service.list_profiles().len(), 2);
}

#[test]
fn own_writes_stay_coherent_and_do_not_clobber_external_edits() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("launch-profiles.json");
    write_profiles(
        &path,
        vec![profile_json("claude-default", "claude", false, true)],
    );
    let mut service = service_at(&root);
    // 即使读路径节流很长，写入前也要强制对齐磁盘。
    service.reload_check_interval = Duration::from_secs(3600);

    write_profiles(
        &path,
        vec![
            profile_json("claude-default", "claude", false, true),
            profile_json("external", "codex", false, false),
        ],
    );
    let created = service
        .create_profile(
            serde_json::from_value(serde_json::json!({
                "name": "Antigravity",
                "targetTools": ["antigravity"],
                "yoloMode": true,
                "isDefault": true,
            }))
            .unwrap(),
        )
        .unwrap();

    let ids: Vec<String> = service.list_profiles().into_iter().map(|p| p.id).collect();
    assert_eq!(
        ids.len(),
        3,
        "external edit must survive our write: {ids:?}"
    );
    assert!(ids.contains(&"external".to_string()));
    assert!(ids.contains(&created.id));
    let on_disk = LaunchProfileService::load_from_file(&path).unwrap();
    assert_eq!(on_disk.profiles.len(), 3);
}

#[test]
fn pin_effective_yolo_sees_profile_created_after_startup() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("launch-profiles.json");
    write_profiles(
        &path,
        vec![profile_json("claude-default", "claude", false, true)],
    );
    let service = service_at(&root);

    let mut request: crate::models::CreateSessionRequest =
        serde_json::from_value(serde_json::json!({
            "projectPath": "/tmp/p", "cols": 80, "rows": 24, "workspaceName": null,
            "providerId": null, "launchProfileId": null, "workspacePath": null,
            "workspaceSnapshotId": null, "resumeId": null, "appendSystemPrompt": null,
            "cliTool": "antigravity",
        }))
        .unwrap();
    let pristine = request.clone();
    service.pin_effective_yolo_mode(&mut request, None);
    assert_eq!(request.yolo_mode, Some(false));

    write_profiles(
        &path,
        vec![
            profile_json("claude-default", "claude", false, true),
            profile_json("agy-default", "antigravity", true, true),
        ],
    );
    let mut request = pristine.clone();
    service.pin_effective_yolo_mode(&mut request, None);
    assert_eq!(request.yolo_mode, Some(true));

    let mut shell = pristine;
    shell.cli_tool = crate::models::CliTool::None;
    service.pin_effective_yolo_mode(&mut shell, None);
    assert_eq!(shell.yolo_mode, None);
}
