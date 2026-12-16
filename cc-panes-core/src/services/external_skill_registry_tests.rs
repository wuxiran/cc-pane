use super::*;

fn write_skill(root: &Path, id: &str, content: &str) -> PathBuf {
    let dir = root.join(id);
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join(SKILL_FILE_NAME);
    fs::write(&path, content).unwrap();
    path
}

#[test]
fn discovers_claude_codex_and_plugin_skills() {
    let temp = tempfile::tempdir().unwrap();
    let claude_root = temp.path().join("claude").join("skills");
    let codex_root = temp.path().join("codex").join("skills");
    let plugins_root = temp.path().join("plugins");
    write_skill(&claude_root, "rust-patterns", "# Rust patterns\nUse Rust.");
    write_skill(&codex_root, "frontend-ui", "# Frontend UI\nUse UI.");
    write_skill(
        &plugins_root.join("ccpanes").join("skills"),
        "check-backend",
        "# Backend check\nCheck backend.",
    );

    let registry = ExternalSkillRegistry::with_roots_for_test(
        vec![
            ("claude".to_string(), claude_root),
            ("codex".to_string(), codex_root),
        ],
        plugins_root,
    );

    let skills = registry.list().unwrap();
    let ids = skills
        .iter()
        .map(|skill| skill.id.as_str())
        .collect::<Vec<_>>();

    assert_eq!(
        ids,
        vec![
            "claude:rust-patterns",
            "codex:frontend-ui",
            "plugin:ccpanes:check-backend"
        ]
    );
}

#[test]
fn every_declared_cli_is_listed_and_filterable_and_a_broken_one_is_isolated() {
    let temp = tempfile::tempdir().unwrap();
    let root = |cli: &str| temp.path().join(cli).join("skills");
    for cli in ["claude", "pi", "omp"] {
        write_skill(&root(cli), "demo", "# Demo");
    }
    // 不是 UTF-8：这一家读失败，其他来源照常
    let broken = root("jcode").join("bad");
    fs::create_dir_all(&broken).unwrap();
    fs::write(broken.join(SKILL_FILE_NAME), [0xff, 0xfe, 0x00]).unwrap();
    let registry = ExternalSkillRegistry::with_roots_for_test(
        ["claude", "jcode", "pi", "omp"]
            .map(|cli| (cli.to_string(), root(cli)))
            .to_vec(),
        temp.path().join("plugins"),
    );
    let ids = |source: Option<&str>| -> Vec<String> {
        registry
            .list_filtered(source)
            .unwrap()
            .into_iter()
            .map(|skill| skill.id)
            .collect()
    };
    assert_eq!(ids(None), vec!["claude:demo", "omp:demo", "pi:demo"]);
    assert_eq!(ids(Some("  ")).len(), 3);
    assert_eq!(ids(Some(" PI ")), vec!["pi:demo"]);
    assert!(ids(Some("plugin")).is_empty());
    let error = registry
        .list_filtered(Some("nope"))
        .unwrap_err()
        .to_string();
    assert!(error.contains("claude, jcode, pi, omp, plugin"), "{error}");
}

/// 以前接受的三个取值必须一直有效。
#[test]
fn builtin_registry_accepts_the_original_source_filters() {
    let registry = ExternalSkillRegistry::with_plugins_root(
        Arc::new(CliToolRegistry::with_builtin_adapters()),
        PathBuf::from("/nonexistent"),
    );
    let kinds = registry.source_kinds();
    for kind in [
        "claude", "codex", "plugin", "pi", "omp", "jcode", "freehand",
    ] {
        assert!(kinds.iter().any(|item| item == kind), "{kind}");
    }
}

#[test]
fn parses_frontmatter_name_and_description() {
    let temp = tempfile::tempdir().unwrap();
    let claude_root = temp.path().join("claude").join("skills");
    let plugins_root = temp.path().join("plugins");
    write_skill(
        &claude_root,
        "rust-patterns",
        "---\nname: Idiomatic Rust\ndescription: Prefer type-safe Rust\n---\nBody",
    );
    let registry = ExternalSkillRegistry::with_roots_for_test(
        vec![("claude".to_string(), claude_root)],
        plugins_root,
    );

    let skill = registry.get("claude:rust-patterns").unwrap().unwrap();

    assert_eq!(skill.name, "Idiomatic Rust");
    assert_eq!(skill.description.as_deref(), Some("Prefer type-safe Rust"));
    assert_eq!(skill.source, ExternalSkillSource::Cli("claude".to_string()));
    assert_eq!(skill.content_sha256.len(), 64);
    assert!(skill.installed_at.is_some());
}

#[test]
fn parses_block_scalar_description_and_ignores_nested_keys() {
    let content = "---\nname: pdf\ndescription: >\n  Extract text from PDFs.\n  Use when the user mentions PDF files.\nmetadata:\n  name: nested-should-not-win\nlicense: Apache-2.0\n---\nBody";
    let (name, description) = parse_skill_metadata(content, "fallback");
    assert_eq!(name, "pdf");
    assert_eq!(
        description.as_deref(),
        Some("Extract text from PDFs. Use when the user mentions PDF files.")
    );
}

#[test]
fn falls_back_to_directory_name_and_first_content_line() {
    let temp = tempfile::tempdir().unwrap();
    let codex_root = temp.path().join("codex").join("skills");
    let plugins_root = temp.path().join("plugins");
    write_skill(&codex_root, "plain-skill", "\n# Plain skill\nBody");
    let registry = ExternalSkillRegistry::with_roots_for_test(
        vec![("codex".to_string(), codex_root)],
        plugins_root,
    );

    let skill = registry.get("codex:plain-skill").unwrap().unwrap();

    assert_eq!(skill.name, "plain-skill");
    assert_eq!(skill.description.as_deref(), Some("Plain skill"));
}

#[test]
fn parses_crlf_frontmatter_with_non_ascii_without_panicking() {
    // 回归 issue #34：CRLF + 长中文 description 会让旧的按 `line_len + 1`
    // 累加的偏移落在多字节 UTF-8 字符内部，slice 时 panic。
    let content = "---\r\nname: guizang-ppt-skill\r\ndescription: 生成横向翻页网页 PPT（单 HTML 文件），含 WebGL 背景、章节幕封、数据大字报、图片网格等模板。当用户提到\"杂志风 PPT\"、\"瑞士风 PPT\"、\"Swiss Style\"时使用。\r\n---\r\n正文内容。";

    let (name, description) = parse_skill_metadata(content, "guizang-ppt-skill");

    assert_eq!(name, "guizang-ppt-skill");
    let description = description.expect("description should be parsed");
    assert!(description.starts_with("生成横向翻页网页 PPT"));
    assert!(description.ends_with("时使用。"));
}

#[test]
fn split_frontmatter_handles_crlf_and_lf_equivalently() {
    let lf = "---\nname: a\ndescription: 你好世界\n---\nbody";
    let crlf = "---\r\nname: a\r\ndescription: 你好世界\r\n---\r\nbody";

    let (fm_lf, body_lf) = split_frontmatter(lf).expect("lf frontmatter");
    let (fm_crlf, body_crlf) = split_frontmatter(crlf).expect("crlf frontmatter");

    assert!(fm_lf.contains("description: 你好世界"));
    assert!(fm_crlf.contains("description: 你好世界"));
    assert_eq!(body_lf, "body");
    assert_eq!(body_crlf, "body");
}
