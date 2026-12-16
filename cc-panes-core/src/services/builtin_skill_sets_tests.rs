use super::*;

fn builtin_fixture(root: &Path, names: &[&str]) -> PathBuf {
    let builtin = root.join("skills").join("builtin");
    std::fs::create_dir_all(builtin.join(".claude-plugin")).unwrap();
    std::fs::write(
        builtin.join(".claude-plugin/plugin.json"),
        "{\"name\":\"ccpanes\"}",
    )
    .unwrap();
    std::fs::write(builtin.join(".ccpanes-default-skills-version"), "1.0").unwrap();
    let skills = builtin.join(MANAGED_SKILLS_SUBDIR);
    std::fs::create_dir_all(&skills).unwrap();
    std::fs::write(skills.join(".ccpanes-default-skills-version"), "1.0").unwrap();
    for name in names {
        std::fs::create_dir_all(skills.join(name)).unwrap();
        std::fs::write(skills.join(name).join(SKILL_FILE), format!("# {name}")).unwrap();
    }
    builtin
}

fn names(selection: &[&str]) -> Vec<String> {
    selection.iter().map(|name| name.to_string()).collect()
}

#[test]
fn full_selection_mounts_the_original_dir() {
    let tmp = tempfile::tempdir().unwrap();
    let builtin = builtin_fixture(tmp.path(), &["ccpanes-a", "ccpanes-b"]);
    assert_eq!(
        builtin_mount_dir(&builtin, &BuiltinSkillSelection::All),
        Some(builtin.clone())
    );
    assert_eq!(
        builtin_mount_dir(&builtin, &BuiltinSkillSelection::Except(Vec::new())),
        Some(builtin.clone())
    );
    // 选了全部（外加一个不存在的名字）也算全选
    assert_eq!(
        builtin_mount_dir(
            &builtin,
            &BuiltinSkillSelection::Only(names(&["ccpanes-a", "ccpanes-b", "ccpanes-gone"]))
        ),
        Some(builtin.clone())
    );
    assert!(!builtin_sets_dir(&builtin).exists());
}

#[test]
fn empty_selection_mounts_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let builtin = builtin_fixture(tmp.path(), &["ccpanes-a"]);
    assert_eq!(
        builtin_mount_dir(&builtin, &BuiltinSkillSelection::Only(Vec::new())),
        None
    );
    assert_eq!(
        builtin_mount_dir(
            &builtin,
            &BuiltinSkillSelection::Except(names(&["ccpanes-a"]))
        ),
        None
    );
    let missing = tmp.path().join("nope");
    assert_eq!(
        builtin_mount_dir(&missing, &BuiltinSkillSelection::All),
        None
    );
}

#[test]
fn subset_dir_contains_only_selected_skills_and_is_reused() {
    let tmp = tempfile::tempdir().unwrap();
    let builtin = builtin_fixture(tmp.path(), &["ccpanes-a", "ccpanes-b", "ccpanes-c"]);
    let subset = builtin_mount_dir(
        &builtin,
        &BuiltinSkillSelection::Except(names(&["ccpanes-b"])),
    )
    .unwrap();
    assert_ne!(subset, builtin);
    assert_eq!(
        subset.parent().unwrap(),
        tmp.path().join("skills").join(BUILTIN_SETS_DIR_NAME)
    );
    assert_eq!(subset.file_name().unwrap().len(), 16);
    assert!(subset.join(".claude-plugin/plugin.json").is_file());
    assert!(subset.join(".ccpanes-default-skills-version").is_file());
    assert!(subset
        .join("skills/.ccpanes-default-skills-version")
        .is_file());
    assert!(subset.join("skills/ccpanes-a/SKILL.md").is_file());
    assert!(subset.join("skills/ccpanes-c/SKILL.md").is_file());
    assert!(!subset.join("skills/ccpanes-b").exists());

    // 同一选择（另一种写法）复用同一目录
    let again = builtin_mount_dir(
        &builtin,
        &BuiltinSkillSelection::Only(names(&["ccpanes-c", "ccpanes-a"])),
    )
    .unwrap();
    assert_eq!(again, subset);
    let set_count = std::fs::read_dir(builtin_sets_dir(&builtin))
        .unwrap()
        .count();
    assert_eq!(set_count, 1);
}

#[test]
fn refresh_rebuilds_sets_in_place_after_rematerialization() {
    let tmp = tempfile::tempdir().unwrap();
    let builtin = builtin_fixture(tmp.path(), &["ccpanes-a", "ccpanes-b"]);
    let only_a = BuiltinSkillSelection::Only(names(&["ccpanes-a"]));
    let subset = builtin_mount_dir(&builtin, &only_a).unwrap();
    std::fs::write(
        builtin.join(".claude-plugin/plugin.json"),
        "{\"version\":\"2\"}",
    )
    .unwrap();
    std::fs::write(builtin.join("skills/ccpanes-a/SKILL.md"), "# a v2").unwrap();

    refresh_builtin_sets(&builtin);
    assert_eq!(
        std::fs::read_to_string(subset.join(".claude-plugin/plugin.json")).unwrap(),
        "{\"version\":\"2\"}"
    );
    assert_eq!(
        std::fs::read_to_string(subset.join("skills/ccpanes-a/SKILL.md")).unwrap(),
        "# a v2"
    );

    // 所选技能下架：子集作废，不再重建
    std::fs::remove_dir_all(builtin.join("skills/ccpanes-a")).unwrap();
    refresh_builtin_sets(&builtin);
    assert!(!subset.exists());
}
