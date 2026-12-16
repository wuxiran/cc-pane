use super::*;
use tempfile::TempDir;

fn svc(tmp: &TempDir) -> PluginService {
    PluginService::new(
        tmp.path().join("plugins"),
        None,
        tmp.path().join("plugin-data"),
    )
}

fn file(path: &str, content: &str) -> PluginTreeFile {
    PluginTreeFile {
        path: path.into(),
        content: content.into(),
        executable: false,
    }
}

#[test]
fn writes_only_inside_granted_roots_and_never_overwrites() {
    let tmp = TempDir::new().unwrap();
    let svc = svc(&tmp);
    let lib = tmp.path().join("lib");
    let target = lib.to_string_lossy().to_string();
    let files = [
        file("CLAUDE.md", "template"),
        file(".claude/skills/a/SKILL.md", "a"),
    ];

    // 没授权
    assert!(svc.write_tree("lib-space", &target, &files, &[]).is_err());
    svc.grant_root("lib-space", &lib).unwrap();
    // 别的插件的授权不算
    assert!(svc.write_tree("other", &target, &files, &[]).is_err());

    fs::create_dir_all(&lib).unwrap();
    fs::write(lib.join("CLAUDE.md"), "mine").unwrap();
    let report = svc
        .write_tree(
            "lib-space",
            &target,
            &files,
            &["inbox".into(), "works".into()],
        )
        .unwrap();
    assert_eq!(report.written, vec![".claude/skills/a/SKILL.md"]);
    assert_eq!(report.kept, vec!["CLAUDE.md"]);
    assert_eq!(fs::read_to_string(lib.join("CLAUDE.md")).unwrap(), "mine");
    assert!(lib.join("inbox").is_dir());

    // 子目录也算在授权里；父目录、兄弟目录不算
    let sub = lib.join("works").to_string_lossy().to_string();
    assert!(svc
        .write_tree("lib-space", &sub, &[file("x.md", "x")], &[])
        .is_ok());
    let parent = tmp.path().to_string_lossy().to_string();
    assert!(svc.write_tree("lib-space", &parent, &files, &[]).is_err());
    let sibling = tmp.path().join("libx").to_string_lossy().to_string();
    assert!(svc.write_tree("lib-space", &sibling, &files, &[]).is_err());

    // 坏路径、..、绝对路径
    assert!(svc
        .write_tree("lib-space", &target, &[file("../x", "")], &[])
        .is_err());
    assert!(svc
        .write_tree("lib-space", &target, &[file("/etc/x", "")], &[])
        .is_err());
    let dotdot = format!("{target}/../escape");
    assert!(svc.write_tree("lib-space", &dotdot, &files, &[]).is_err());

    svc.clear_grants("lib-space");
    assert!(svc.write_tree("lib-space", &target, &files, &[]).is_err());
}

#[test]
fn limits_and_symlinks_are_enforced() {
    let tmp = TempDir::new().unwrap();
    let svc = svc(&tmp);
    let lib = tmp.path().join("lib");
    fs::create_dir_all(&lib).unwrap();
    svc.grant_root("p", &lib).unwrap();
    let target = lib.to_string_lossy().to_string();
    let many: Vec<_> = (0..=MAX_TREE_FILES)
        .map(|i| file(&format!("f{i}"), ""))
        .collect();
    assert!(svc.write_tree("p", &target, &many, &[]).is_err());
    let big = [file("big", &"x".repeat(MAX_TREE_BYTES + 1))];
    assert!(svc.write_tree("p", &target, &big, &[]).is_err());
    #[cfg(unix)]
    {
        let outside = tmp.path().join("outside");
        fs::create_dir_all(&outside).unwrap();
        std::os::unix::fs::symlink(&outside, lib.join("link")).unwrap();
        assert!(svc
            .write_tree("p", &target, &[file("link/evil.md", "x")], &[])
            .is_err());
        assert!(!outside.join("evil.md").exists());

        let script = PluginTreeFile {
            path: "run.sh".into(),
            content: "#!/bin/sh".into(),
            executable: true,
        };
        svc.write_tree("p", &target, &[script], &[]).unwrap();
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(lib.join("run.sh"))
            .unwrap()
            .permissions()
            .mode();
        assert_ne!(mode & 0o111, 0);
    }
}

#[test]
fn user_paths_expand_home_and_reject_relative() {
    let home = dirs::home_dir().unwrap();
    assert_eq!(
        resolve_user_path("~/CC-Panes-Library").unwrap(),
        home.join("CC-Panes-Library")
    );
    assert!(resolve_user_path("relative/x").is_err());
    assert!(resolve_user_path("/a/../b").is_err());
}
