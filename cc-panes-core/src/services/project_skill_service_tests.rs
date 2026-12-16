use super::*;
use tempfile::TempDir;

fn project() -> (TempDir, String) {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().to_string_lossy().to_string();
    (tmp, path)
}

fn write_skill(project: &str, root: &str, rel: &str, content: &str) {
    let dir = Path::new(project).join(root).join(rel);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("SKILL.md"), content).unwrap();
}

/// 改为从 adapter 声明反向生成之前，这张表是手写的；内容、顺序、推荐标记逐项对照。
#[test]
fn roots_match_the_former_hand_written_table() {
    let expected = [
        (
            ".agents/skills",
            "codex cursor opencode pi omp jcode kimi gemini antigravity freehand",
            true,
        ),
        (".claude/skills", "claude cursor opencode omp jcode", true),
        (".cursor/skills", "cursor", false),
        (".codex/skills", "cursor", false),
        (".gemini/skills", "gemini", false),
        (".opencode/skills", "opencode", false),
        (".grok/skills", "grok", false),
        (".pi/skills", "pi", false),
        (".omp/skills", "omp", false),
        (".jcode/skills", "jcode", false),
        (".kimi-code/skills", "kimi", false),
        (".freehand/skills", "freehand", false),
    ];
    let actual: Vec<(&str, String, bool)> = ProjectSkillService::roots()
        .iter()
        .map(|root| (root.root, root.consumers.join(" "), root.recommended))
        .collect();
    let expected: Vec<(&str, String, bool)> = expected
        .iter()
        .map(|(root, consumers, recommended)| (*root, consumers.to_string(), *recommended))
        .collect();
    assert_eq!(actual, expected);
}

#[test]
fn list_scans_all_roots_nested_dirs_and_reports_consumers() {
    let (_tmp, project) = project();
    write_skill(
        &project,
        ".claude/skills",
        "pdf",
        "---\nname: pdf\ndescription: Read PDFs\n---\nbody",
    );
    write_skill(
        &project,
        ".agents/skills",
        "team/deploy",
        "# deploy\nShip it",
    );
    std::fs::create_dir_all(Path::new(&project).join(".agents/skills/team/deploy/scripts"))
        .unwrap();
    std::fs::write(
        Path::new(&project).join(".agents/skills/team/deploy/scripts/run.sh"),
        "x",
    )
    .unwrap();
    // 没有 SKILL.md 的目录不算；隐藏目录跳过
    std::fs::create_dir_all(Path::new(&project).join(".cursor/skills/.hidden")).unwrap();
    std::fs::write(
        Path::new(&project).join(".cursor/skills/.hidden/SKILL.md"),
        "x",
    )
    .unwrap();
    std::fs::create_dir_all(Path::new(&project).join(".cursor/skills/empty")).unwrap();

    let skills = ProjectSkillService::new().list(&project).unwrap();
    let ids: Vec<_> = skills.iter().map(|s| s.id.as_str()).collect();
    assert_eq!(
        ids,
        vec![".agents/skills::team/deploy", ".claude/skills::pdf"]
    );

    let deploy = &skills[0];
    assert_eq!(deploy.name, "deploy");
    assert_eq!(deploy.description.as_deref(), Some("deploy"));
    assert!(deploy.has_scripts);
    assert_eq!(deploy.file_count, 2);
    assert_eq!(
        deploy.consumers,
        vec![
            "codex",
            "cursor",
            "opencode",
            "pi",
            "omp",
            "jcode",
            "kimi",
            "gemini",
            "antigravity",
            "freehand"
        ]
    );

    let pdf = &skills[1];
    assert_eq!(pdf.description.as_deref(), Some("Read PDFs"));
    assert_eq!(
        pdf.consumers,
        vec!["claude", "cursor", "opencode", "omp", "jcode"]
    );
    assert_eq!(pdf.rel_dir, "pdf");
}

#[test]
fn save_scaffolds_frontmatter_for_new_skills_and_keeps_existing() {
    let (_tmp, project) = project();
    let svc = ProjectSkillService::new();
    let created = svc.save(&project, ".claude/skills", "review", "").unwrap();
    assert_eq!(created.name, "review");
    let content = svc
        .read(&project, ".claude/skills", "review")
        .unwrap()
        .unwrap();
    assert!(content.content.starts_with("---\nname: review\n"));
    assert_eq!(content.files, vec!["SKILL.md"]);

    let custom = "---\nname: review\ndescription: Custom\n---\nDo it";
    svc.save(&project, ".claude/skills", "review", custom)
        .unwrap();
    let again = svc
        .read(&project, ".claude/skills", "review")
        .unwrap()
        .unwrap();
    assert_eq!(again.content, custom);
    assert_eq!(again.skill.description.as_deref(), Some("Custom"));

    // 无 frontmatter 的正文会被包一层 scaffold，但正文保留
    svc.save(&project, ".claude/skills", "plain", "Just do X")
        .unwrap();
    let plain = svc
        .read(&project, ".claude/skills", "plain")
        .unwrap()
        .unwrap();
    assert!(plain.content.contains("Just do X"));
    assert!(plain.content.starts_with("---"));
}

#[test]
fn save_rejects_bad_names_and_unknown_roots() {
    let (_tmp, project) = project();
    let svc = ProjectSkillService::new();
    assert!(svc.save(&project, ".claude/skills", "", "x").is_err());
    assert!(svc
        .save(&project, ".claude/skills", "../evil", "x")
        .is_err());
    assert!(svc
        .save(&project, ".claude/skills", ".hidden", "x")
        .is_err());
    assert!(svc
        .save(&project, ".claude/skills", "Has Space", "x")
        .is_err());
    assert!(svc.save(&project, ".claude/skills", "UPPER", "x").is_err());
    assert!(svc.save(&project, "node_modules", "ok", "x").is_err());
    assert!(svc
        .save(&project, ".agents/skills", "ok-name_1", "x")
        .is_ok());
}

#[test]
fn delete_and_move_between_roots() {
    let (_tmp, project) = project();
    let svc = ProjectSkillService::new();
    write_skill(&project, ".claude/skills", "pdf", "# pdf");
    std::fs::write(Path::new(&project).join(".claude/skills/pdf/notes.md"), "n").unwrap();

    let moved = svc
        .move_to_root(&project, ".claude/skills", "pdf", ".agents/skills")
        .unwrap();
    assert_eq!(moved.root, ".agents/skills");
    assert_eq!(moved.file_count, 2);
    assert!(!Path::new(&project).join(".claude/skills/pdf").exists());
    assert!(Path::new(&project)
        .join(".agents/skills/pdf/notes.md")
        .is_file());

    // 目标已存在拒绝覆盖
    write_skill(&project, ".claude/skills", "pdf", "# other");
    assert!(svc
        .move_to_root(&project, ".claude/skills", "pdf", ".agents/skills")
        .is_err());

    assert!(svc.delete(&project, ".agents/skills", "pdf").unwrap());
    assert!(!svc.delete(&project, ".agents/skills", "pdf").unwrap());
    assert!(svc.delete(&project, ".agents/skills", "../../etc").is_err());
}

#[test]
fn import_dir_copies_everything_except_ccpanes_metadata() {
    let (_tmp, project) = project();
    let source_tmp = TempDir::new().unwrap();
    let source = source_tmp.path().join("obsidian");
    std::fs::create_dir_all(source.join("references")).unwrap();
    std::fs::write(
        source.join("SKILL.md"),
        "---\nname: obsidian\ndescription: Notes\n---\n",
    )
    .unwrap();
    std::fs::write(source.join("references/A.md"), "a").unwrap();
    std::fs::write(source.join("skill.json"), "{}").unwrap();

    let svc = ProjectSkillService::new();
    let imported = svc
        .import_dir(&project, ".agents/skills", "obsidian", &source, false)
        .unwrap();
    assert_eq!(imported.description.as_deref(), Some("Notes"));
    assert_eq!(imported.file_count, 2);
    assert!(!Path::new(&project)
        .join(".agents/skills/obsidian/skill.json")
        .exists());

    assert!(svc
        .import_dir(&project, ".agents/skills", "obsidian", &source, false)
        .is_err());
    assert!(svc
        .import_dir(&project, ".agents/skills", "obsidian", &source, true)
        .is_ok());

    let no_skill = source_tmp.path().join("nope");
    std::fs::create_dir_all(&no_skill).unwrap();
    assert!(svc
        .import_dir(&project, ".agents/skills", "nope", &no_skill, false)
        .is_err());
}

#[test]
fn list_for_projects_skips_missing_repos_and_keeps_the_rest() {
    let (_tmp, project) = project();
    write_skill(
        &project,
        ".claude/skills",
        "pdf",
        "---\nname: pdf\ndescription: Read PDFs\n---\n",
    );
    let svc = ProjectSkillService::new();
    let listed = svc.list_for_projects([
        (project.clone(), Some("alpha".into())),
        (
            "D:/does-not-exist-ccpanes-scan".into(),
            Some("ghost".into()),
        ),
    ]);
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].project_alias.as_deref(), Some("alpha"));
    assert_eq!(listed[0].skill.name, "pdf");
    assert_eq!(listed[0].project_path, project);
}

#[test]
fn read_bundled_and_bundled_dir_round_trip() {
    let tmp = TempDir::new().unwrap();
    let skill_dir = tmp.path().join("skills").join("launch-task");
    std::fs::create_dir_all(&skill_dir).unwrap();
    std::fs::write(
        skill_dir.join("SKILL.md"),
        "---\nname: launch-task\ndescription: Launch\n---\nGo\n",
    )
    .unwrap();
    std::fs::write(skill_dir.join("notes.md"), "n").unwrap();

    let svc = ProjectSkillService::new();
    let content = svc
        .read_bundled(tmp.path(), "launch-task")
        .unwrap()
        .unwrap();
    assert_eq!(content.skill.root, "builtin");
    assert_eq!(content.skill.name, "launch-task");
    assert_eq!(content.files, vec!["SKILL.md", "notes.md"]);
    assert!(svc.read_bundled(tmp.path(), "missing").unwrap().is_none());
    assert!(ProjectSkillService::bundled_dir(tmp.path(), "launch-task").is_ok());
    assert!(ProjectSkillService::bundled_dir(tmp.path(), "missing").is_err());
    assert!(ProjectSkillService::bundled_dir(tmp.path(), "../evil").is_err());

    let namespaced = tmp.path().join("skills").join("ccpanes-browse-sessions");
    std::fs::create_dir_all(&namespaced).unwrap();
    std::fs::write(
        namespaced.join("SKILL.md"),
        "---\nname: browse-sessions\n---\nHi\n",
    )
    .unwrap();
    let aliased = svc
        .read_bundled(tmp.path(), "browse-sessions")
        .unwrap()
        .unwrap();
    assert_eq!(aliased.skill.rel_dir, "ccpanes-browse-sessions");
    assert!(ProjectSkillService::bundled_dir(tmp.path(), "browse-sessions").is_ok());
}
