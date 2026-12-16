use super::*;
use tempfile::TempDir;

fn service() -> (TempDir, WorkspaceSkillService) {
    let tmp = TempDir::new().unwrap();
    let paths = AppPaths::new(Some(tmp.path().to_string_lossy().to_string()));
    (tmp, WorkspaceSkillService::new(Arc::new(paths)))
}

#[test]
fn empty_workspace_has_no_mount_root_and_lists_nothing() {
    let (_tmp, svc) = service();
    assert!(svc.list("alpha").unwrap().is_empty());
    assert!(svc.mount_root("alpha").is_none());
    assert!(svc.mount_root("  ").is_none());
}

#[test]
fn save_creates_plugin_layout_and_mount_root_appears() {
    let (tmp, svc) = service();
    let saved = svc.save("alpha", "review", "").unwrap();
    assert_eq!(saved.root, WORKSPACE_SKILL_ROOT);
    assert_eq!(saved.id, "workspace::review");
    assert_eq!(
        saved.consumers,
        vec![
            "claude",
            "codex",
            "kimi",
            "opencode",
            "cursor",
            "grok",
            "pi",
            "omp",
            "antigravity",
            "freehand"
        ]
    );

    let root = tmp.path().join("workspaces").join("alpha").join("skills");
    assert!(root.join(".claude-plugin").join("plugin.json").is_file());
    assert!(root
        .join("skills")
        .join("review")
        .join("SKILL.md")
        .is_file());
    assert_eq!(svc.mount_root("alpha"), Some(root));

    let manifest: serde_json::Value = serde_json::from_slice(
        &std::fs::read(
            tmp.path()
                .join("workspaces/alpha/skills/.claude-plugin/plugin.json"),
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(manifest["name"], "ccpanes-workspace-alpha");
}

#[test]
fn read_all_delete_and_import_roundtrip() {
    let (_tmp, svc) = service();
    svc.save("alpha", "a", "---\nname: a\ndescription: A\n---\nDo A")
        .unwrap();
    svc.save("alpha", "b", "Do B").unwrap();
    let all = svc.read_all("alpha").unwrap();
    assert_eq!(all.len(), 2);
    assert_eq!(all[0].skill.description.as_deref(), Some("A"));

    let source = TempDir::new().unwrap();
    let src = source.path().join("pdf");
    std::fs::create_dir_all(src.join("scripts")).unwrap();
    std::fs::write(src.join("SKILL.md"), "---\nname: pdf\n---\n").unwrap();
    std::fs::write(src.join("scripts/x.py"), "").unwrap();
    std::fs::write(src.join("skill.json"), "{}").unwrap();
    let imported = svc.import_dir("alpha", "pdf", &src, false).unwrap();
    assert!(imported.has_scripts);
    assert_eq!(imported.file_count, 2);
    assert!(svc.import_dir("alpha", "pdf", &src, false).is_err());

    assert!(svc.delete("alpha", "a").unwrap());
    assert!(!svc.delete("alpha", "a").unwrap());
    assert_eq!(svc.list("alpha").unwrap().len(), 2);
    assert!(svc.delete("alpha", "../../x").is_err());
}

#[test]
fn rejects_bad_workspace_names() {
    let (_tmp, svc) = service();
    assert!(svc.list("../etc").is_err());
    assert!(svc.list("a/b").is_err());
    assert!(svc.save("", "x", "").is_err());
}

#[test]
fn slug_is_manifest_safe() {
    assert_eq!(slug("My Space 2"), "my-space-2");
    assert_eq!(slug("默认工作空间"), "workspace");
    assert_eq!(slug("--a--"), "a");
}
