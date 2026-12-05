use super::*;
use tempfile::TempDir;

fn write_plugin(dir: &Path, id: &str, api: u32) {
    fs::create_dir_all(dir).unwrap();
    fs::write(
        dir.join("plugin.json"),
        format!(
            r#"{{"id":"{id}","apiVersion":{api},"name":"N {id}","version":"1.0.0","permissions":["ui"],"entries":{{"web":"web.js","styles":["s.css"]}}}}"#
        ),
    )
    .unwrap();
    fs::write(dir.join("web.js"), "export function activate() {}").unwrap();
    fs::write(dir.join("s.css"), "").unwrap();
}

fn service(tmp: &TempDir) -> PluginService {
    PluginService::new(
        tmp.path().join("plugins"),
        Some(tmp.path().join("examples")),
        tmp.path().join("plugin-data"),
    )
}

#[test]
fn install_copies_enables_and_lists() {
    let tmp = TempDir::new().unwrap();
    let src = tmp.path().join("src/glow");
    write_plugin(&src, "glow", 1);
    fs::create_dir_all(src.join(".git")).unwrap();
    fs::write(src.join(".git/HEAD"), "x").unwrap();

    let svc = service(&tmp);
    let manifest = svc.install_from_dir(&src).unwrap();
    assert_eq!(manifest.id, "glow");
    assert!(svc.root().join("glow/web.js").is_file());
    assert!(!svc.root().join("glow/.git").exists());

    let list = svc.list();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].source, PluginSource::Installed);
    assert!(list[0].enabled);
    assert_eq!(list[0].error, None);
}

#[test]
fn upgrade_keeps_disabled_state_and_replaces_files() {
    let tmp = TempDir::new().unwrap();
    let src = tmp.path().join("src/glow");
    write_plugin(&src, "glow", 1);
    let svc = service(&tmp);
    svc.install_from_dir(&src).unwrap();
    svc.set_enabled("glow", false).unwrap();
    fs::write(src.join("web.js"), "// v2").unwrap();
    svc.install_from_dir(&src).unwrap();
    assert_eq!(
        fs::read_to_string(svc.root().join("glow/web.js")).unwrap(),
        "// v2"
    );
    assert!(!svc.list()[0].enabled);
    // 没有残留的 staging / trash 目录
    let leftovers: Vec<_> = fs::read_dir(svc.root())
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with('.') && e.path().is_dir())
        .collect();
    assert!(leftovers.is_empty());
}

#[test]
fn rejects_bad_manifests() {
    let tmp = TempDir::new().unwrap();
    let svc = service(&tmp);

    let newer = tmp.path().join("src/newer");
    write_plugin(&newer, "newer", PLUGIN_HOST_API_VERSION + 1);
    assert!(svc
        .inspect(&newer)
        .unwrap_err()
        .to_string()
        .contains("升级"));

    let bad_id = tmp.path().join("src/bad");
    write_plugin(&bad_id, "Bad_Id", 1);
    assert!(svc.inspect(&bad_id).is_err());

    let escape = tmp.path().join("src/escape");
    write_plugin(&escape, "escape", 1);
    let text = fs::read_to_string(escape.join("plugin.json"))
        .unwrap()
        .replace("\"web.js\"", "\"../web.js\"");
    fs::write(escape.join("plugin.json"), text).unwrap();
    assert!(svc.inspect(&escape).is_err());

    let perm = tmp.path().join("src/perm");
    write_plugin(&perm, "perm", 1);
    let text = fs::read_to_string(perm.join("plugin.json"))
        .unwrap()
        .replace("[\"ui\"]", "[\"ui\",\"network\"]");
    fs::write(perm.join("plugin.json"), text).unwrap();
    assert!(svc
        .inspect(&perm)
        .unwrap_err()
        .to_string()
        .contains("network"));

    assert!(svc.list().is_empty());
}

#[test]
fn broken_installed_plugin_is_listed_with_error() {
    let tmp = TempDir::new().unwrap();
    let svc = service(&tmp);
    let dir = svc.root().join("broken");
    write_plugin(&dir, "other", 1);
    let list = svc.list();
    assert_eq!(list.len(), 1);
    assert!(list[0].error.as_deref().unwrap().contains("不一致"));
    assert!(list[0].manifest.is_some());
}

#[test]
fn examples_show_until_installed() {
    let tmp = TempDir::new().unwrap();
    write_plugin(&tmp.path().join("examples/edge"), "edge", 1);
    let svc = service(&tmp);
    assert_eq!(svc.list()[0].source, PluginSource::Example);
    svc.install_example("edge").unwrap();
    let list = svc.list();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].source, PluginSource::Installed);
    assert!(svc.install_example("nope").is_err());
}

#[test]
fn resolve_file_stays_inside_plugin_dir() {
    let tmp = TempDir::new().unwrap();
    let src = tmp.path().join("src/glow");
    write_plugin(&src, "glow", 1);
    let svc = service(&tmp);
    svc.install_from_dir(&src).unwrap();
    fs::write(svc.root().join("state-secret.txt"), "x").unwrap();

    assert!(svc.resolve_file("glow", "web.js").is_ok());
    assert!(svc.resolve_file("glow", "../state.json").is_err());
    assert!(svc.resolve_file("glow", "/etc/passwd").is_err());
    assert!(svc.resolve_file("glow", "missing.js").is_err());
    assert!(svc.resolve_file("..", "x").is_err());
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(
            svc.root().join("state-secret.txt"),
            svc.root().join("glow/link.txt"),
        )
        .unwrap();
        assert!(svc.resolve_file("glow", "link.txt").is_err());
    }
}

#[test]
fn uninstall_and_toggle() {
    let tmp = TempDir::new().unwrap();
    let src = tmp.path().join("src/glow");
    write_plugin(&src, "glow", 1);
    let svc = service(&tmp);
    assert!(svc.set_enabled("glow", true).is_err());
    svc.install_from_dir(&src).unwrap();
    svc.uninstall("glow", false).unwrap();
    assert!(svc.list().is_empty());
    // 重装后是新装，默认启用
    svc.install_from_dir(&src).unwrap();
    assert!(svc.list()[0].enabled);
}

fn write_plugin_with(dir: &Path, id: &str, permissions: &str) {
    write_plugin(dir, id, 2);
    let text = fs::read_to_string(dir.join("plugin.json"))
        .unwrap()
        .replace("[\"ui\"]", permissions);
    fs::write(dir.join("plugin.json"), text).unwrap();
}

#[test]
fn api_v2_and_new_permissions_are_accepted() {
    let tmp = TempDir::new().unwrap();
    let svc = service(&tmp);
    let src = tmp.path().join("src/full");
    write_plugin_with(
        &src,
        "full",
        r#"["ui","sessions","layout","data","llm","files"]"#,
    );
    let manifest = svc.inspect(&src).unwrap();
    assert_eq!(manifest.api_version, 2);
    assert_eq!(manifest.permissions.len(), 6);
}

#[test]
fn backend_permission_check_reads_installed_manifest() {
    let tmp = TempDir::new().unwrap();
    let svc = service(&tmp);
    let src = tmp.path().join("src/notes");
    write_plugin_with(&src, "notes", r#"["ui","data"]"#);
    // 没装
    assert!(svc.require_permission("notes", "data").is_err());
    svc.install_from_dir(&src).unwrap();
    assert!(svc.require_permission("notes", "data").is_ok());
    // 没声明
    let err = svc.require_permission("notes", "files").unwrap_err();
    assert!(err.to_string().contains("files"));
    // 停用后拒绝
    svc.set_enabled("notes", false).unwrap();
    assert!(svc.require_permission("notes", "data").is_err());
    assert!(svc.require_permission("../x", "data").is_err());
}

#[test]
fn data_documents_round_trip_and_list() {
    let tmp = TempDir::new().unwrap();
    let svc = service(&tmp);
    assert_eq!(svc.data_get("notes", "a").unwrap(), None);
    svc.data_set("notes", "project.1", &serde_json::json!({"t": "一"}))
        .unwrap();
    svc.data_set("notes", "project.2", &serde_json::json!([1, 2]))
        .unwrap();
    svc.data_set("notes", "settings", &serde_json::json!(true))
        .unwrap();
    assert_eq!(
        svc.data_get("notes", "project.1").unwrap(),
        Some(serde_json::json!({"t": "一"}))
    );
    assert!(tmp
        .path()
        .join("plugin-data/notes/project.1.json")
        .is_file());
    assert_eq!(
        svc.data_list("notes", Some("project.")).unwrap(),
        vec!["project.1", "project.2"]
    );
    assert_eq!(svc.data_list("notes", None).unwrap().len(), 3);
    assert!(svc.data_delete("notes", "settings").unwrap());
    assert!(!svc.data_delete("notes", "settings").unwrap());
    assert!(svc
        .data_set("notes", "../x", &serde_json::json!(1))
        .is_err());
    assert!(svc.data_get("../x", "a").is_err());
    let big = serde_json::Value::String("x".repeat(MAX_PLUGIN_DOC_BYTES + 1));
    assert!(svc.data_set("notes", "big", &big).is_err());
    // 损坏的文档报错，不当成空
    fs::write(tmp.path().join("plugin-data/notes/bad.json"), "{").unwrap();
    assert!(svc.data_get("notes", "bad").is_err());
}

#[test]
fn media_import_dedupes_and_uninstall_keeps_data_unless_purged() {
    let tmp = TempDir::new().unwrap();
    let svc = service(&tmp);
    let src = tmp.path().join("src/wall");
    write_plugin_with(&src, "wall", r#"["ui","data","files"]"#);
    svc.install_from_dir(&src).unwrap();
    let clip = tmp.path().join("my clip.mp4");
    fs::write(&clip, b"video").unwrap();
    let first = svc.media_import("wall", &clip).unwrap();
    let second = svc.media_import("wall", &clip).unwrap();
    assert_eq!(first.name, "my-clip.mp4");
    assert_eq!(second.name, "my-clip-1.mp4");
    assert!(svc.media_path("wall", "my-clip.mp4").unwrap().is_file());
    assert!(svc.media_path("wall", "../state.json").is_err());
    assert_eq!(svc.media_list("wall").unwrap().len(), 2);
    assert!(svc.media_remove("wall", "my-clip-1.mp4").unwrap());
    assert!(svc.media_import("wall", tmp.path()).is_err());

    svc.data_set("wall", "config", &serde_json::json!({}))
        .unwrap();
    svc.uninstall("wall", false).unwrap();
    assert!(tmp.path().join("plugin-data/wall/config.json").is_file());
    svc.install_from_dir(&src).unwrap();
    svc.uninstall("wall", true).unwrap();
    assert!(!tmp.path().join("plugin-data/wall").exists());
}

#[test]
fn installed_plugin_reports_newer_bundled_version() {
    let tmp = TempDir::new().unwrap();
    let bundled = tmp.path().join("examples/edge");
    write_plugin(&bundled, "edge", 1);
    let svc = service(&tmp);
    svc.install_example("edge").unwrap();
    assert_eq!(svc.list()[0].bundled_version, None);
    let text = fs::read_to_string(bundled.join("plugin.json"))
        .unwrap()
        .replace("1.0.0", "1.1.0");
    fs::write(bundled.join("plugin.json"), text).unwrap();
    assert_eq!(svc.list()[0].bundled_version.as_deref(), Some("1.1.0"));
}
