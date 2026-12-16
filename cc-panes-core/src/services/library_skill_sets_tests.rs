use super::*;
use crate::services::InstalledUserSkill;

pub(crate) fn user_skill(root: &Path, id: &str, content: &str) -> UserSkillContent {
    let dir = root.join("skills").join("user").join(id);
    std::fs::create_dir_all(&dir).unwrap();
    let md = dir.join("SKILL.md");
    std::fs::write(&md, content).unwrap();
    UserSkillContent {
        skill: InstalledUserSkill {
            id: id.into(),
            name: id.into(),
            description: None,
            category: None,
            tags: Vec::new(),
            version: "1".into(),
            license: None,
            homepage_url: None,
            source_url: None,
            content_sha256: "x".into(),
            installed_at: "t".into(),
            file_path: Some(md.to_string_lossy().into_owned()),
            provenance: None,
            gone: false,
        },
        content: content.into(),
    }
}

fn good(id: &str) -> String {
    format!("---\nname: {id}\ndescription: does {id}\n---\nbody")
}

#[test]
fn materializes_plugin_root_and_reuses_it() {
    let tmp = tempfile::tempdir().unwrap();
    let skills_root = tmp.path().join("skills");
    let a = user_skill(tmp.path(), "alpha", &good("alpha"));
    let b = user_skill(tmp.path(), "beta", &good("beta"));

    let mount = library_mount_dir(&skills_root, &[a.clone(), b.clone()]).unwrap();
    assert_eq!(
        mount.dir.parent().unwrap(),
        skills_root.join(LIBRARY_SETS_DIR_NAME)
    );
    let manifest: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(mount.dir.join(".claude-plugin/plugin.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(manifest["name"], LIBRARY_PLUGIN_NAME);
    assert!(mount.dir.join("skills/alpha/SKILL.md").is_file());
    assert!(mount.dir.join("skills/beta/SKILL.md").is_file());
    assert_eq!(
        mount.mounted_ids.iter().cloned().collect::<Vec<_>>(),
        vec!["alpha", "beta"]
    );

    // 顺序不同的同一选择复用同一目录
    let again = library_mount_dir(&skills_root, &[b, a]).unwrap();
    assert_eq!(again.dir, mount.dir);
    let sets = std::fs::read_dir(skills_root.join(LIBRARY_SETS_DIR_NAME))
        .unwrap()
        .count();
    assert_eq!(sets, 1);
}

#[test]
fn skills_without_frontmatter_stay_out_of_the_mount() {
    let tmp = tempfile::tempdir().unwrap();
    let skills_root = tmp.path().join("skills");
    let plain = user_skill(tmp.path(), "plain", "# no frontmatter");
    let no_desc = user_skill(tmp.path(), "nodesc", "---\nname: nodesc\n---\nbody");
    assert!(library_mount_dir(&skills_root, &[plain.clone(), no_desc]).is_none());

    let ok = user_skill(tmp.path(), "ok", &good("ok"));
    let mount = library_mount_dir(&skills_root, &[plain, ok]).unwrap();
    assert_eq!(mount.mounted_ids.len(), 1);
    assert!(!mount.dir.join("skills/plain").exists());
}

#[test]
fn materialize_failure_returns_none() {
    let tmp = tempfile::tempdir().unwrap();
    // skills 根是个文件，建不了 library-sets/
    let skills_root = tmp.path().join("skills-file");
    std::fs::write(&skills_root, "x").unwrap();
    let a = user_skill(tmp.path(), "alpha", &good("alpha"));
    assert!(library_mount_dir(&skills_root, &[a]).is_none());
}

#[test]
fn only_local_runtimes_whose_adapter_consumes_mounts_are_mountable() {
    let registry = cc_cli_adapters::CliToolRegistry::with_builtin_adapters();
    let profile = |id: &str| registry.get(id).unwrap().injection_profile();
    for id in ["claude", "codex", "cursor"] {
        assert!(library_skills_mountable(&profile(id), "local"), "{id}");
        assert!(!library_skills_mountable(&profile(id), "wsl"), "{id} wsl");
        assert!(!library_skills_mountable(&profile(id), "ssh"), "{id} ssh");
    }
    // 没有原生技能通道的 CLI 回退内联
    assert!(!library_skills_mountable(&profile("jcode"), "local"));
}
