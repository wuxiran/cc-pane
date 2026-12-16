use super::*;

fn plugin(root: &Path, skills: &[&str]) -> String {
    fs::create_dir_all(root.join(".claude-plugin")).unwrap();
    fs::write(root.join(".claude-plugin/plugin.json"), "{}").unwrap();
    for name in skills {
        let dir = root.join("skills").join(name);
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join(SKILL_FILE),
            format!("---\nname: {name}\n---\nbody-{name}\n"),
        )
        .unwrap();
    }
    root.to_string_lossy().into_owned()
}

#[test]
fn skill_dirs_are_deduplicated_first_wins_and_skip_non_skills() {
    let temp = tempfile::tempdir().unwrap();
    let builtin = plugin(&temp.path().join("builtin"), &["ccpanes-a", "shared"]);
    let workspace = plugin(&temp.path().join("ws"), &["shared", "team"]);
    fs::create_dir_all(temp.path().join("ws/skills/not-a-skill")).unwrap();
    let dirs = mount_skill_dirs(&[builtin.clone(), workspace, "/does/not/exist".into()]);
    let names: Vec<_> = dirs.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(names, vec!["ccpanes-a", "shared", "team"]);
    assert!(dirs[1].1.starts_with(&builtin));
    assert_eq!(
        mount_skill_roots(&[builtin.clone()]),
        vec![PathBuf::from(&builtin).join("skills")]
    );
}

#[test]
fn staging_builds_both_manifests_and_agents_layout() {
    let temp = tempfile::tempdir().unwrap();
    let builtin = plugin(&temp.path().join("builtin"), &["ccpanes-a"]);
    let data = temp.path().join("data");
    let layout = StagingLayout {
        cursor_plugin: true,
        agents_skills: true,
    };
    let dir = stage_session_skills(&data, "sess-1", &[builtin], layout).unwrap();
    assert!(dir.join(".claude-plugin/plugin.json").is_file());
    assert!(fs::read_to_string(dir.join(".cursor-plugin/plugin.json"))
        .unwrap()
        .contains(SESSION_PLUGIN_NAME));
    assert!(fs::read_to_string(dir.join("skills/ccpanes-a/SKILL.md"))
        .unwrap()
        .contains("body-ccpanes-a"));
    // agy 布局是真实目录 + 真实文件（不跟随链接的扫描器也能读到）
    let agents_skill = dir.join(".agents/skills/ccpanes-a");
    let meta = fs::symlink_metadata(&agents_skill).unwrap();
    assert!(meta.is_dir() && !meta.file_type().is_symlink());
    let skill_md = fs::symlink_metadata(agents_skill.join(SKILL_FILE)).unwrap();
    assert!(skill_md.is_file() && !skill_md.file_type().is_symlink());
    assert!(fs::read_to_string(agents_skill.join(SKILL_FILE))
        .unwrap()
        .contains("body-ccpanes-a"));
    // 重建是幂等的：同一会话再 staging 一次不报错
    assert!(stage_session_skills(
        &data,
        "sess-1",
        &[plugin(&temp.path().join("builtin"), &["ccpanes-a"])],
        layout
    )
    .is_some());
}

#[test]
fn no_skills_or_unsafe_session_means_no_staging() {
    let temp = tempfile::tempdir().unwrap();
    let empty = temp.path().join("empty");
    fs::create_dir_all(&empty).unwrap();
    let data = temp.path().join("data");
    let mounts = [empty.to_string_lossy().into_owned()];
    assert!(stage_session_skills(&data, "sess", &mounts, StagingLayout::default()).is_none());
    let builtin = plugin(&temp.path().join("b"), &["x"]);
    assert!(stage_session_skills(&data, "../evil", &[builtin], StagingLayout::default()).is_none());
    assert!(!data.join(SKILL_STAGING_DIR_NAME).exists());
}

#[test]
fn retired_staging_is_collected_after_retention_but_sources_survive() {
    let temp = tempfile::tempdir().unwrap();
    let builtin = plugin(&temp.path().join("builtin"), &["ccpanes-a"]);
    let data = temp.path().join("data");
    let dir =
        stage_session_skills(&data, "old", &[builtin.clone()], StagingLayout::default()).unwrap();
    let root = dir.parent().unwrap().to_path_buf();
    collect_at(
        &root,
        "new",
        std::time::SystemTime::now() + RETIRED_STAGING_RETENTION * 2,
    );
    assert!(
        dir.is_dir(),
        "no retirement marker means the session may still be alive"
    );
    retire_session_staging(&data, "old");
    collect_at(&root, "new", std::time::SystemTime::now());
    assert!(dir.is_dir(), "retention not yet elapsed");
    collect_at(
        &root,
        "new",
        std::time::SystemTime::now() + RETIRED_STAGING_RETENTION * 2,
    );
    assert!(!dir.exists());
    assert!(!retired_marker(&dir).exists());
    assert!(Path::new(&builtin)
        .join("skills/ccpanes-a/SKILL.md")
        .is_file());
}

#[cfg(unix)]
#[test]
fn agents_layout_copies_through_symlinked_sources_and_cleanup_keeps_sources() {
    let temp = tempfile::tempdir().unwrap();
    let real = plugin(&temp.path().join("real"), &["linked-skill"]);
    // 挂载根下的技能目录本身是符号链接（内置技能的真实形态）
    let mount = temp.path().join("mount");
    fs::create_dir_all(mount.join("skills")).unwrap();
    std::os::unix::fs::symlink(
        Path::new(&real).join("skills/linked-skill"),
        mount.join("skills/linked-skill"),
    )
    .unwrap();
    let data = temp.path().join("data");
    let layout = StagingLayout {
        cursor_plugin: false,
        agents_skills: true,
    };
    let dir = stage_session_skills(
        &data,
        "agy-1",
        &[mount.to_string_lossy().into_owned()],
        layout,
    )
    .unwrap();
    let copied = dir.join(".agents/skills/linked-skill");
    assert!(!fs::symlink_metadata(&copied)
        .unwrap()
        .file_type()
        .is_symlink());
    assert!(!fs::symlink_metadata(copied.join(SKILL_FILE))
        .unwrap()
        .file_type()
        .is_symlink());
    // 其余 CLI 的 `skills/` 仍是链接
    assert!(fs::symlink_metadata(dir.join("skills/linked-skill"))
        .unwrap()
        .file_type()
        .is_symlink());

    retire_session_staging(&data, "agy-1");
    collect_at(
        dir.parent().unwrap(),
        "other",
        std::time::SystemTime::now() + RETIRED_STAGING_RETENTION * 2,
    );
    assert!(!dir.exists());
    assert!(Path::new(&real)
        .join("skills/linked-skill/SKILL.md")
        .is_file());
}

/// 审阅 #8：卸载时回收崩溃遗留（无退休标记）的 staging——只回收能证明是我们建的、
/// 且超过保留期的；用户放进去的东西、刚建的（可能正在用）都不动。
#[test]
fn uninstall_collects_provably_owned_orphan_stagings_only() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join(SKILL_STAGING_DIR_NAME);
    let hooks_only = root.join("agy-orphan");
    fs::create_dir_all(hooks_only.join(".agents")).unwrap();
    fs::write(
        hooks_only.join(".agents/hooks.json"),
        r#"{"cc-panes-state-turn-end":{"Stop":[]}}"#,
    )
    .unwrap();
    let prompt_only = root.join("agy-prompt");
    fs::create_dir_all(prompt_only.join(".ccpanes")).unwrap();
    fs::write(prompt_only.join(".ccpanes/system-prompt.json"), "{}").unwrap();
    let foreign_hooks = root.join("foreign-hooks");
    fs::create_dir_all(foreign_hooks.join(".agents")).unwrap();
    fs::write(
        foreign_hooks.join(".agents/hooks.json"),
        r#"{"mine":{"Stop":[]}}"#,
    )
    .unwrap();
    let foreign_files = root.join("foreign-files");
    fs::create_dir_all(&foreign_files).unwrap();
    fs::write(foreign_files.join("notes.txt"), "keep").unwrap();
    fs::create_dir_all(foreign_files.join(".ccpanes")).unwrap();
    fs::write(foreign_files.join(".ccpanes/system-prompt.json"), "{}").unwrap();

    // 刚建的：保留期内，不收
    let (removed, failed) = collect_for_uninstall_at(&root, std::time::SystemTime::now());
    assert!(removed.is_empty() && failed.is_empty());

    let later = std::time::SystemTime::now() + RETIRED_STAGING_RETENTION * 2;
    let (mut removed, failed) = collect_for_uninstall_at(&root, later);
    removed.sort();
    assert_eq!(removed, vec![hooks_only.clone(), prompt_only.clone()]);
    assert!(failed.is_empty());
    assert!(foreign_hooks.is_dir());
    assert!(foreign_files.join("notes.txt").is_file());
}
