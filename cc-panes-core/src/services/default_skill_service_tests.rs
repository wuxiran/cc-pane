use super::*;
use std::fs;

#[test]
fn bundled_codex_dispatch_skill_materializes_without_mcp_or_user_home_changes() {
    let templates = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../src-tauri/resources/claude-bundle/default-skills");
    let service = DefaultSkillService::new(templates.clone());
    let root = tempfile::tempdir().unwrap();
    let files = service
        .materialize_managed_bundle(root.path(), "test")
        .unwrap();
    let target = root.path().join("skills/ccpanes-codex/SKILL.md");
    assert!(files.contains(&target));
    assert_eq!(
        fs::read_to_string(&target).unwrap().trim(),
        fs::read_to_string(templates.join("codex.md"))
            .unwrap()
            .trim()
    );
    let plugin: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(root.path().join(".claude-plugin/plugin.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(plugin["name"], "ccpanes");
}

fn unique_temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "cc-panes-default-skill-{}-{}",
        name,
        uuid::Uuid::new_v4()
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn remove_dir(path: &Path) {
    let _ = fs::remove_dir_all(path);
}

/// 造一个最小模板目录：manifest + 一个模板 + 哈希清单（含该模板渲染后的哈希）
fn templates_with_hashes(root: &Path, published: &[&str]) {
    fs::create_dir_all(root).unwrap();
    fs::write(
        root.join("manifest.json"),
        r#"{"namespace":"ccpanes","variables":{},"skills":[{"name":"launch-task","file":"launch-task.md"}]}"#,
    )
    .unwrap();
    fs::write(
        root.join("launch-task.md"),
        "---\nname: ccpanes-launch-task\ndescription: d\n---\n\nBody",
    )
    .unwrap();
    let hashes: Vec<String> = published
        .iter()
        .map(|content| DefaultSkillService::sha256_hex(content.as_bytes()))
        .collect();
    fs::write(
        root.join(LEGACY_HASH_FILE_NAME),
        serde_json::json!({ "sha256": hashes }).to_string(),
    )
    .unwrap();
}

#[test]
fn test_replace_variables() {
    let mut vars = HashMap::new();
    vars.insert("app_name".to_string(), "CC-Panes".to_string());
    vars.insert("mcp_server_name".to_string(), "ccpanes".to_string());

    let template = "Use {{app_name}} with MCP server {{mcp_server_name}}.";
    let result = DefaultSkillService::replace_variables(template, &vars);
    assert_eq!(result, "Use CC-Panes with MCP server ccpanes.");
}

#[test]
fn manifest_v1_and_v2_parse_with_compatible_delivery_metadata() {
    let v1: SkillManifest = serde_json::from_str(
        r#"{"namespace":"ccpanes","skills":[{"name":"legacy","file":"legacy.md"}]}"#,
    )
    .unwrap();
    assert_eq!(v1.schema_version, 1);
    assert!(!v1.skills[0].delivery.portable);
    assert!(v1.skills[0].delivery.modes.is_empty());

    let v2: SkillManifest = serde_json::from_str(
        r#"{"schemaVersion":2,"namespace":"ccpanes","skills":[{"name":"portable","file":"portable.md","delivery":{"portable":true,"modes":["nativeSkill","sessionPrompt"],"requiresCcpanesMcp":true}}]}"#,
    )
    .unwrap();
    assert_eq!(v2.schema_version, 2);
    assert!(v2.skills[0].delivery.portable);
    assert_eq!(
        v2.skills[0].delivery.modes,
        vec![
            SkillDeliveryMode::NativeSkill,
            SkillDeliveryMode::SessionPrompt
        ]
    );
    assert!(v2.skills[0].delivery.requires_ccpanes_mcp);
}

#[test]
fn portable_entries_only_render_for_declared_native_delivery_modes() {
    let root = unique_temp_dir("portable-delivery");
    fs::write(root.join("command.md"), "# command").unwrap();
    fs::write(root.join("skill.md"), "# skill").unwrap();
    fs::write(root.join("legacy.md"), "# legacy").unwrap();
    let manifest = SkillManifest {
        schema_version: 2,
        namespace: BUNDLED_NAMESPACE.to_string(),
        variables: HashMap::new(),
        skills: vec![
            SkillEntry {
                name: "command".to_string(),
                file: "command.md".to_string(),
                delivery: BundledSkillDelivery {
                    portable: true,
                    modes: vec![SkillDeliveryMode::NativeCommand],
                    requires_ccpanes_mcp: false,
                },
                descriptions: BTreeMap::new(),
                requires_setting: None,
            },
            SkillEntry {
                name: "skill".to_string(),
                file: "skill.md".to_string(),
                delivery: BundledSkillDelivery {
                    portable: true,
                    modes: vec![SkillDeliveryMode::NativeSkill],
                    requires_ccpanes_mcp: false,
                },
                descriptions: BTreeMap::new(),
                requires_setting: None,
            },
            SkillEntry {
                name: "legacy".to_string(),
                file: "legacy.md".to_string(),
                delivery: BundledSkillDelivery::default(),
                descriptions: BTreeMap::new(),
                requires_setting: None,
            },
        ],
    };
    let service = DefaultSkillService::new(root.clone());

    let command_delivery = service
        .render_bundle(
            &manifest,
            SkillDeliveryMode::NativeCommand,
            &SkillGateContext::default(),
        )
        .unwrap();
    assert_eq!(
        command_delivery
            .skills
            .iter()
            .map(|entry| entry.dir_name.as_str())
            .collect::<Vec<_>>(),
        vec!["ccpanes-command", "ccpanes-legacy"]
    );

    let skills = service
        .render_bundle(
            &manifest,
            SkillDeliveryMode::NativeSkill,
            &SkillGateContext::default(),
        )
        .unwrap();
    assert_eq!(
        skills
            .skills
            .iter()
            .map(|entry| entry.dir_name.as_str())
            .collect::<Vec<_>>(),
        vec!["ccpanes-skill", "ccpanes-legacy"]
    );
    remove_dir(&root);
}

#[test]
fn pi_skills_require_explicit_non_mcp_pi_delivery() {
    let root = unique_temp_dir("pi-delivery");
    fs::write(root.join("native.md"), "# native").unwrap();
    fs::write(root.join("pi.md"), "# pi").unwrap();
    fs::write(root.join("pi-mcp.md"), "# pi mcp").unwrap();
    fs::write(root.join("legacy.md"), "# legacy").unwrap();
    let manifest = SkillManifest {
        schema_version: 2,
        namespace: BUNDLED_NAMESPACE.to_string(),
        variables: HashMap::new(),
        skills: vec![
            SkillEntry {
                name: "native".to_string(),
                file: "native.md".to_string(),
                delivery: BundledSkillDelivery {
                    portable: true,
                    modes: vec![SkillDeliveryMode::NativeSkill],
                    requires_ccpanes_mcp: false,
                },
                descriptions: BTreeMap::new(),
                requires_setting: None,
            },
            SkillEntry {
                name: "pi".to_string(),
                file: "pi.md".to_string(),
                delivery: BundledSkillDelivery {
                    portable: true,
                    modes: vec![SkillDeliveryMode::PiSkill],
                    requires_ccpanes_mcp: false,
                },
                descriptions: BTreeMap::new(),
                requires_setting: None,
            },
            SkillEntry {
                name: "pi-mcp".to_string(),
                file: "pi-mcp.md".to_string(),
                delivery: BundledSkillDelivery {
                    portable: true,
                    modes: vec![SkillDeliveryMode::PiSkill],
                    requires_ccpanes_mcp: true,
                },
                descriptions: BTreeMap::new(),
                requires_setting: None,
            },
            SkillEntry {
                name: "legacy".to_string(),
                file: "legacy.md".to_string(),
                delivery: BundledSkillDelivery::default(),
                descriptions: BTreeMap::new(),
                requires_setting: None,
            },
        ],
    };
    let service = DefaultSkillService::new(root.clone());

    let pi = service
        .render_bundle(
            &manifest,
            SkillDeliveryMode::PiSkill,
            &SkillGateContext::default(),
        )
        .unwrap();

    assert_eq!(
        pi.skills
            .iter()
            .map(|entry| entry.dir_name.as_str())
            .collect::<Vec<_>>(),
        vec!["ccpanes-pi"]
    );
    remove_dir(&root);
}

#[test]
fn portable_session_prompt_respects_selection_and_mcp_requirements() {
    let root = unique_temp_dir("portable-session-prompt");
    fs::write(
        root.join("manifest.json"),
        r#"{
                "schemaVersion": 2,
                "namespace": "ccpanes",
                "skills": [
                    {
                        "name": "dispatch",
                        "file": "dispatch.md",
                        "delivery": {
                            "portable": true,
                            "modes": ["sessionPrompt"],
                            "requiresCcpanesMcp": true
                        }
                    },
                    {
                        "name": "local-review",
                        "file": "review.md",
                        "delivery": {
                            "portable": true,
                            "modes": ["sessionPrompt"],
                            "requiresCcpanesMcp": false
                        }
                    },
                    { "name": "legacy", "file": "legacy.md" }
                ]
            }"#,
    )
    .unwrap();
    fs::write(
        root.join("dispatch.md"),
        "---\nname: dispatch\n---\n# Dispatch\nUse MCP.",
    )
    .unwrap();
    fs::write(root.join("review.md"), "# Review\nInspect the diff.").unwrap();
    fs::write(root.join("legacy.md"), "# Legacy").unwrap();
    let service = DefaultSkillService::new(root.clone());
    let selected = vec![
        "local-review".to_string(),
        "dispatch".to_string(),
        "dispatch".to_string(),
        "legacy".to_string(),
    ];

    let prompt = service
        .portable_session_prompt(&selected, true)
        .expect("session prompt");
    assert!(prompt.contains("## ccpanes-local-review\n# Review"));
    assert!(prompt.contains("## ccpanes-dispatch\n# Dispatch"));
    assert!(!prompt.contains("name: dispatch"));
    assert_eq!(prompt.matches("## ccpanes-dispatch").count(), 1);
    assert!(!prompt.contains("ccpanes-legacy"));

    let without_mcp = service
        .portable_session_prompt(&selected, false)
        .expect("non-MCP session prompt");
    assert!(without_mcp.contains("ccpanes-local-review"));
    assert!(!without_mcp.contains("ccpanes-dispatch"));
    remove_dir(&root);
}

#[test]
fn test_build_codex_skill_markdown_adds_frontmatter() {
    let markdown = DefaultSkillService::build_codex_skill_markdown(
        "ccpanes",
        "launch-task",
        "# 启动任务\n\nBody",
    );

    assert!(markdown.starts_with("---\nname: 'ccpanes-launch-task'\n"));
    assert!(markdown.contains("description: 'CC-Panes bundled skill: 启动任务'"));
    assert!(markdown.ends_with("# 启动任务\n\nBody\n"));
}

#[test]
fn test_build_codex_skill_markdown_passes_through_existing_frontmatter() {
    let raw = "---\nname: ccpanes-launch-task\ndescription: Launch a new Claude session.\n---\n\n# 启动任务\n\nBody";
    let markdown = DefaultSkillService::build_codex_skill_markdown("ccpanes", "launch-task", raw);

    // 已有 frontmatter 时直接透传，不再追加第二层
    assert!(markdown.starts_with("---\nname: ccpanes-launch-task\n"));
    assert_eq!(markdown.matches("---\n").count(), 2);
    assert!(markdown.ends_with("Body\n"));
}

#[test]
fn test_materialize_writes_plugin_manifest_and_skills() {
    let templates = unique_temp_dir("materialize-templates");
    templates_with_hashes(&templates, &[]);
    let target = unique_temp_dir("materialize-target");

    let svc = DefaultSkillService::new(templates.clone());
    let written = svc.materialize_managed_bundle(&target, "1.2.3").unwrap();

    assert_eq!(written.len(), 1);
    let skill_md = target
        .join(MANAGED_SKILLS_SUBDIR)
        .join("ccpanes-launch-task")
        .join("SKILL.md");
    assert!(skill_md.is_file());

    // Claude 插件清单必须存在且是合法 JSON，name 即命名空间（决定菜单里的 `ccpanes:` 前缀）
    let manifest_path = target.join(".claude-plugin").join("plugin.json");
    assert!(manifest_path.is_file());
    let parsed: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&manifest_path).unwrap()).unwrap();
    assert_eq!(parsed["name"], "ccpanes");
    assert_eq!(parsed["version"], "1.2.3");

    assert_eq!(
        fs::read_to_string(target.join(VERSION_FILE_NAME)).unwrap(),
        "1.2.3"
    );

    remove_dir(&templates);
    remove_dir(&target);
}

/// 造一个带两条 skill 的模板目录：`plain` 无条件，`gated` 要求 `performance.heavyGateEnabled`。
fn templates_with_gated_skill(root: &Path) {
    fs::create_dir_all(root).unwrap();
    fs::write(
        root.join("manifest.json"),
        r#"{"schemaVersion":2,"namespace":"ccpanes","variables":{},"skills":[
                {"name":"plain","file":"plain.md"},
                {"name":"gated","file":"gated.md","requiresSetting":"performance.heavyGateEnabled"}
            ]}"#,
    )
    .unwrap();
    fs::write(
        root.join("plain.md"),
        "---
name: ccpanes-plain
description: d
---

P",
    )
    .unwrap();
    fs::write(
        root.join("gated.md"),
        "---
name: ccpanes-gated
description: d
---

G",
    )
    .unwrap();
    fs::write(
        root.join(LEGACY_HASH_FILE_NAME),
        serde_json::json!({ "sha256": [] }).to_string(),
    )
    .unwrap();
}

fn managed_dir_names(target: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(target.join(MANAGED_SKILLS_SUBDIR))
        .unwrap()
        .flatten()
        .filter(|entry| entry.path().is_dir())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// `requiresSetting` 三态：缺省无条件；设置打开 → 物化；关闭 → 不物化且已有目录被清。
#[test]
fn requires_setting_gates_materialization_in_three_states() {
    let templates = unique_temp_dir("gated-templates");
    templates_with_gated_skill(&templates);
    let target = unique_temp_dir("gated-target");
    let svc = DefaultSkillService::new(templates.clone());

    // 1. 默认门（啥都没开）：只有无条件的 plain
    svc.materialize_managed_bundle(&target, "1.0.0").unwrap();
    assert_eq!(managed_dir_names(&target), vec!["ccpanes-plain"]);

    // 2. 开关打开：gated 出现，无需重启
    let enabled = SkillGateContext::with_enabled([SkillGateContext::HEAVY_GATE_SETTING]);
    let written = svc
        .materialize_managed_bundle_gated(&target, "1.0.0", &enabled)
        .unwrap();
    assert_eq!(written.len(), 2);
    assert_eq!(
        managed_dir_names(&target),
        vec!["ccpanes-gated", "ccpanes-plain"]
    );

    // 3. 开关关闭：gated 目录被当 stale 清掉；无关设置打开不算
    let other = SkillGateContext::with_enabled(["performance.somethingElse"]);
    svc.materialize_managed_bundle_gated(&target, "1.0.0", &other)
        .unwrap();
    assert_eq!(managed_dir_names(&target), vec!["ccpanes-plain"]);

    remove_dir(&templates);
    remove_dir(&target);
}

#[test]
fn manifest_schema_parses_requires_setting_and_defaults_to_none() {
    let manifest: SkillManifest = serde_json::from_str(
        r#"{"schemaVersion":2,"namespace":"ccpanes","skills":[
                {"name":"a","file":"a.md"},
                {"name":"b","file":"b.md","requiresSetting":"performance.heavyGateEnabled"}
            ]}"#,
    )
    .unwrap();
    assert_eq!(manifest.skills[0].requires_setting, None);
    assert_eq!(
        manifest.skills[1].requires_setting.as_deref(),
        Some("performance.heavyGateEnabled")
    );
    let gate = SkillGateContext::default();
    assert!(gate.allows(&manifest.skills[0]));
    assert!(!gate.allows(&manifest.skills[1]));
    assert!(
        SkillGateContext::with_enabled(["performance.heavyGateEnabled"])
            .allows(&manifest.skills[1])
    );
}

#[test]
fn skill_gate_context_from_settings_tracks_heavy_gate_toggle() {
    let mut settings = crate::models::settings::AppSettings::default();
    assert!(SkillGateContext::from_app_settings(&settings)
        .enabled_settings
        .is_empty());
    settings.performance.heavy_gate_enabled = true;
    assert!(SkillGateContext::from_app_settings(&settings)
        .enabled_settings
        .contains(SkillGateContext::HEAVY_GATE_SETTING));
}

/// 内置清单里的 heavy-run 必须是门控条目：门禁关着的用户不该看到它。
#[test]
fn bundled_heavy_run_is_gated_by_heavy_gate_setting() {
    let manifest =
        DefaultSkillService::load_manifest(&bundled_templates_dir().join("manifest.json"))
            .expect("bundled manifest");
    let heavy_run = manifest
        .skills
        .iter()
        .find(|skill| skill.name == "heavy-run")
        .expect("heavy-run entry");
    assert_eq!(
        heavy_run.requires_setting.as_deref(),
        Some(SkillGateContext::HEAVY_GATE_SETTING)
    );
    assert!(
        !heavy_run.delivery.requires_ccpanes_mcp,
        "heavy-run talks to ctl, not MCP"
    );
    // 其他条目都无条件（有新门控 skill 时在此登记）
    for skill in manifest
        .skills
        .iter()
        .filter(|skill| skill.name != "heavy-run")
    {
        assert_eq!(
            skill.requires_setting, None,
            "{} unexpectedly gated",
            skill.name
        );
    }
}

#[test]
fn test_materialize_removes_stale_managed_skill_dirs() {
    let templates = unique_temp_dir("materialize-stale-templates");
    templates_with_hashes(&templates, &[]);
    let target = unique_temp_dir("materialize-stale-target");
    let stale = target
        .join(MANAGED_SKILLS_SUBDIR)
        .join("ccpanes-removed-skill");
    fs::create_dir_all(&stale).unwrap();

    let svc = DefaultSkillService::new(templates.clone());
    svc.materialize_managed_bundle(&target, "1.0.0").unwrap();

    assert!(!stale.exists());
    remove_dir(&templates);
    remove_dir(&target);
}

/// **核心回归锁**：迁移清理只删内容哈希命中的发布物。
/// 用户自建的、手改过的一律保留——这是本次改动要修的历史缺陷。
#[test]
fn test_legacy_cleanup_preserves_user_authored_and_modified_skills() {
    let published = "---\nname: ccpanes-launch-task\n---\n\nPublished body\n";
    let templates = unique_temp_dir("legacy-templates");
    templates_with_hashes(&templates, &[published]);

    let skills_root = unique_temp_dir("legacy-skills-root");

    // ① 我们发布的原样文件 → 应被删
    let pristine = skills_root.join("ccpanes-launch-task");
    fs::create_dir_all(&pristine).unwrap();
    fs::write(pristine.join("SKILL.md"), published).unwrap();

    // ② 同前缀但用户自建 → 必须保留
    let user_authored = skills_root.join("ccpanes-mine");
    fs::create_dir_all(&user_authored).unwrap();
    fs::write(user_authored.join("SKILL.md"), "my own skill").unwrap();

    // ③ 我们发布过但用户改过 → 必须保留
    let modified = skills_root.join("ccpanes-recall");
    fs::create_dir_all(&modified).unwrap();
    fs::write(modified.join("SKILL.md"), "---\nname: x\n---\nEDITED").unwrap();

    // ④ 与我们无关的目录 → 不碰
    let unrelated = skills_root.join("user-skill");
    fs::create_dir_all(&unrelated).unwrap();

    let svc = DefaultSkillService::new(templates.clone());
    let report = svc.cleanup_legacy_injected_roots(&[], std::slice::from_ref(&skills_root));

    assert!(!pristine.exists(), "published skill should be removed");
    assert!(user_authored.is_dir(), "user-authored skill must survive");
    assert!(modified.is_dir(), "user-modified skill must survive");
    assert!(unrelated.is_dir(), "unrelated skill must survive");

    assert!(report.removed.iter().any(|p| p == &pristine));
    assert!(report.preserved.iter().any(|p| p == &user_authored));
    assert!(report.preserved.iter().any(|p| p == &modified));

    remove_dir(&templates);
    remove_dir(&skills_root);
}

/// 哈希清单缺失时必须「什么都不删」，而不是退化成按前缀批量删。
#[test]
fn test_legacy_cleanup_without_hash_manifest_removes_nothing() {
    let templates = unique_temp_dir("legacy-nohash-templates");
    fs::create_dir_all(&templates).unwrap();
    let skills_root = unique_temp_dir("legacy-nohash-skills");
    let owned = skills_root.join("ccpanes-launch-task");
    fs::create_dir_all(&owned).unwrap();
    fs::write(owned.join("SKILL.md"), "anything").unwrap();

    let svc = DefaultSkillService::new(templates.clone());
    let report = svc.cleanup_legacy_injected_roots(&[], std::slice::from_ref(&skills_root));

    assert!(owned.is_dir(), "must not delete without a hash manifest");
    assert!(report.removed.is_empty());

    remove_dir(&templates);
    remove_dir(&skills_root);
}

/// 目录里除 SKILL.md 外还有别的文件 → 说明用户在用，即使哈希命中也保留。
#[test]
fn test_legacy_cleanup_preserves_dir_with_extra_files() {
    let published = "---\nname: ccpanes-launch-task\n---\n\nPublished body\n";
    let templates = unique_temp_dir("legacy-extra-templates");
    templates_with_hashes(&templates, &[published]);
    let skills_root = unique_temp_dir("legacy-extra-skills");
    let owned = skills_root.join("ccpanes-launch-task");
    fs::create_dir_all(&owned).unwrap();
    fs::write(owned.join("SKILL.md"), published).unwrap();
    fs::write(owned.join("notes.md"), "user notes").unwrap();

    let svc = DefaultSkillService::new(templates.clone());
    svc.cleanup_legacy_injected_roots(&[], std::slice::from_ref(&skills_root));

    assert!(owned.is_dir(), "dir with user files must survive");

    remove_dir(&templates);
    remove_dir(&skills_root);
}

/// CRLF 归一：Windows 上历史写入带 \r\n，内容一致时仍应识别为发布物。
#[test]
fn test_legacy_cleanup_matches_crlf_variant() {
    let published = "---\nname: ccpanes-launch-task\n---\n\nPublished body\n";
    let templates = unique_temp_dir("legacy-crlf-templates");
    templates_with_hashes(&templates, &[published]);
    let skills_root = unique_temp_dir("legacy-crlf-skills");
    let owned = skills_root.join("ccpanes-launch-task");
    fs::create_dir_all(&owned).unwrap();
    fs::write(owned.join("SKILL.md"), published.replace('\n', "\r\n")).unwrap();

    let svc = DefaultSkillService::new(templates.clone());
    svc.cleanup_legacy_injected_roots(&[], std::slice::from_ref(&skills_root));

    assert!(!owned.exists(), "CRLF variant should still be recognized");

    remove_dir(&templates);
    remove_dir(&skills_root);
}

#[test]
fn test_legacy_cleanup_once_is_idempotent() {
    let templates = unique_temp_dir("legacy-once-templates");
    templates_with_hashes(&templates, &[]);
    let data_dir = unique_temp_dir("legacy-once-data");
    let report_path = data_dir.join(LEGACY_CLEANUP_REPORT_FILE_NAME);

    let svc = DefaultSkillService::new(templates.clone());
    let registry = CliToolRegistry::new();

    // 第一次：跑了，写下标记
    let first = svc
        .cleanup_legacy_injected_once(&registry, &report_path)
        .unwrap();
    assert!(first.is_some());
    assert!(report_path.is_file());

    // 第二次：标记已在，直接跳过
    let second = svc
        .cleanup_legacy_injected_once(&registry, &report_path)
        .unwrap();
    assert!(second.is_none());

    remove_dir(&templates);
    remove_dir(&data_dir);
}

#[test]
fn test_command_root_cleanup_preserves_unknown_files() {
    let published = "# published command\n";
    let templates = unique_temp_dir("legacy-cmd-templates");
    templates_with_hashes(&templates, &[published]);
    let commands_root = unique_temp_dir("legacy-cmd-root");
    let ns = commands_root.join(BUNDLED_NAMESPACE);
    fs::create_dir_all(&ns).unwrap();
    fs::write(ns.join("launch-task.md"), published).unwrap();
    fs::write(ns.join("my-own.md"), "mine").unwrap();

    let svc = DefaultSkillService::new(templates.clone());
    svc.cleanup_legacy_injected_roots(std::slice::from_ref(&commands_root), &[]);

    assert!(!ns.join("launch-task.md").exists());
    assert!(ns.join("my-own.md").is_file());
    assert!(ns.is_dir(), "namespace dir kept while user files remain");

    remove_dir(&templates);
    remove_dir(&commands_root);
}

#[test]
fn test_cleanup_injected_skill_dirs_removes_only_owned_namespace() {
    let root = unique_temp_dir("uninstall-skills");
    fs::create_dir_all(root.join("ccpanes-launch-task")).unwrap();
    fs::create_dir_all(root.join("ccpanes-old-skill")).unwrap();
    fs::create_dir_all(root.join("user-skill")).unwrap();
    fs::write(root.join(VERSION_FILE_NAME), "1.2.3").unwrap();

    let removed = DefaultSkillService::cleanup_injected_skill_dirs(&root).unwrap();

    assert_eq!(removed.len(), 3);
    assert!(!root.join("ccpanes-launch-task").exists());
    assert!(!root.join("ccpanes-old-skill").exists());
    assert!(!root.join(VERSION_FILE_NAME).exists());
    assert!(root.join("user-skill").is_dir());
    remove_dir(&root);
}

// -----------------------------------------------------------------
// 随包模板的回归锁（直接读 src-tauri/resources 下的真实模板）
// -----------------------------------------------------------------

/// Codex 把 skill 索引行里的 description **硬截断到 116 字符**
/// （实测 codex 0.145 的 `<skills_instructions>` 块，大量条目精确等于该长度且词中截断）。
/// 超出部分 Codex 永远看不到，所以排除条款绝不能只写在 description 尾部。
///
/// 该数字来自对二进制行为的实测，可能随 Codex 升版变化——改这里时
/// 一并复核 rollout 里的真实截断长度。
const CODEX_DESCRIPTION_BUDGET: usize = 116;

fn bundled_templates_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("src-tauri")
        .join("resources")
        .join("claude-bundle")
        .join("default-skills")
}

fn each_bundled_template(mut visit: impl FnMut(&str, &str, &str)) {
    let root = bundled_templates_dir();
    let manifest = DefaultSkillService::load_manifest(&root.join("manifest.json"))
        .expect("bundled manifest must be readable");
    assert!(!manifest.skills.is_empty());
    for entry in &manifest.skills {
        let raw = fs::read_to_string(root.join(&entry.file))
            .unwrap_or_else(|error| panic!("read {}: {error}", entry.file));
        let rendered = DefaultSkillService::replace_variables(&raw, &manifest.variables);
        visit(&entry.name, &entry.file, &rendered);
    }
}

fn frontmatter_field(content: &str, key: &str) -> Option<String> {
    let trimmed = content.trim_start_matches('\u{feff}');
    let mut lines = trimmed.lines();
    if lines.next().map(str::trim) != Some("---") {
        return None;
    }
    for line in lines {
        if line.trim() == "---" {
            break;
        }
        if let Some(rest) = line.strip_prefix(&format!("{key}:")) {
            return Some(rest.trim().trim_matches('"').trim_matches('\'').to_string());
        }
    }
    None
}

/// description 的**前 116 字符**必须自足：说清做什么 + 何时用，且不半词截断。
#[test]
fn bundled_descriptions_fit_codex_truncation_budget() {
    each_bundled_template(|name, file, content| {
        let description = frontmatter_field(content, "description")
            .unwrap_or_else(|| panic!("{file} has no description"));
        let visible: String = description.chars().take(CODEX_DESCRIPTION_BUDGET).collect();
        assert!(
            !visible.trim().is_empty(),
            "{name}: empty visible description"
        );
        // 截断点落在词中间 = 前 116 字符不是一句完整的话
        if description.chars().count() > CODEX_DESCRIPTION_BUDGET {
            let next = description
                .chars()
                .nth(CODEX_DESCRIPTION_BUDGET)
                .unwrap_or(' ');
            let last = visible.chars().last().unwrap_or(' ');
            assert!(
                !(last.is_ascii_alphanumeric() && next.is_ascii_alphanumeric()),
                "{name}: description is cut mid-word at {CODEX_DESCRIPTION_BUDGET} chars; \
                     keep the leading sentence self-contained and move the rest after it"
            );
        }
    });
}

/// Codex 展示的是 frontmatter 的 `name:`（不是目录名），
/// 少了前缀就会与用户/第三方 skill 撞名。
#[test]
fn bundled_names_carry_namespace_prefix() {
    each_bundled_template(|name, file, content| {
        let declared =
            frontmatter_field(content, "name").unwrap_or_else(|| panic!("{file} has no name"));
        assert_eq!(
            declared,
            format!("{BUNDLED_NAMESPACE}-{name}"),
            "{file}: frontmatter name must be namespaced"
        );
    });
}

/// UI 的中英介绍放清单 `descriptions`，每条内置 skill 两种语言都得有，
/// 且不能残留 `{{app_name}}` 之类占位符。
#[test]
fn bundled_manifest_carries_zh_and_en_descriptions() {
    let svc = DefaultSkillService::new(bundled_templates_dir());
    let listed = svc.list_bundled();
    assert!(!listed.is_empty());
    for skill in listed {
        for locale in ["zh-CN", "en"] {
            let text = skill.descriptions.get(locale).unwrap_or_else(|| {
                panic!("{}: manifest is missing descriptions.{locale}", skill.name)
            });
            assert!(
                !text.trim().is_empty(),
                "{}: empty {locale} description",
                skill.name
            );
            assert!(
                !text.contains("{{"),
                "{}: {locale} description still has a placeholder",
                skill.name
            );
        }
    }
}

/// `trigger:` 是自造字段，Claude 与 Codex 都不消费——留着只会误导维护者
/// 以为它参与匹配。触发词应写在 description 或正文里。
#[test]
fn bundled_templates_have_no_custom_trigger_field() {
    each_bundled_template(|_, file, content| {
        assert!(
            frontmatter_field(content, "trigger").is_none(),
            "{file}: `trigger:` is consumed by no harness; fold it into description/body"
        );
    });
}

#[test]
fn pi_skill_injection_preserves_unlisted_user_skill_dirs() {
    let root = unique_temp_dir("inject-pi");
    let preserved = root.join("ccpanes-user-skill");
    fs::create_dir_all(&preserved).unwrap();
    fs::write(preserved.join("SKILL.md"), "user content").unwrap();
    let svc = DefaultSkillService::new(PathBuf::from("/nonexistent"));
    let rendered = RenderedBundle {
        namespace: "ccpanes".to_string(),
        skills: vec![RenderedSkill {
            dir_name: "ccpanes-pi-only".to_string(),
            skill_md: "---\nname: ccpanes-pi-only\ndescription: Pi-only test skill.\n---\n"
                .to_string(),
        }],
    };

    svc.inject_pi_skills_for_tool("pi", &root, &rendered, "1.2.3");

    assert_eq!(
        fs::read_to_string(preserved.join("SKILL.md")).unwrap(),
        "user content"
    );
    assert!(root.join("ccpanes-pi-only").join("SKILL.md").is_file());
    assert_eq!(
        fs::read_to_string(root.join(VERSION_FILE_NAME)).unwrap(),
        "1.2.3"
    );
    remove_dir(&root);
}

#[test]
fn managed_pi_skill_publish_renders_templates_into_agent_root_without_cleanup() {
    let root = unique_temp_dir("managed-pi");
    let templates = root.join("templates");
    fs::create_dir_all(&templates).unwrap();
    fs::write(
        templates.join("manifest.json"),
        r#"{
                "schemaVersion": 2,
                "namespace": "ccpanes",
                "skills": [
                    {
                        "name": "pi-portable",
                        "file": "pi-portable.md",
                        "delivery": {
                            "portable": true,
                            "modes": ["piSkill"],
                            "requiresCcpanesMcp": false
                        }
                    },
                    {
                        "name": "pi-needs-mcp",
                        "file": "pi-needs-mcp.md",
                        "delivery": {
                            "portable": true,
                            "modes": ["piSkill"],
                            "requiresCcpanesMcp": true
                        }
                    },
                    {
                        "name": "native-only",
                        "file": "native-only.md",
                        "delivery": {
                            "portable": true,
                            "modes": ["nativeSkill"],
                            "requiresCcpanesMcp": false
                        }
                    },
                    { "name": "legacy", "file": "legacy.md" }
                ]
            }"#,
    )
    .unwrap();
    fs::write(
        templates.join("pi-portable.md"),
        "# Pi portable\n\nRendered directly from bundled templates.",
    )
    .unwrap();
    fs::write(templates.join("pi-needs-mcp.md"), "# Pi MCP").unwrap();
    fs::write(templates.join("native-only.md"), "# Native").unwrap();
    fs::write(templates.join("legacy.md"), "# Legacy").unwrap();

    let agent_root = root.join("managed-agent");
    let preserved = agent_root.join("skills").join("ccpanes-user-skill");
    let untouched = agent_root.join("skills").join("user-skill");
    fs::create_dir_all(&preserved).unwrap();
    fs::create_dir_all(&untouched).unwrap();
    fs::write(preserved.join("SKILL.md"), "user ccpanes content").unwrap();
    fs::write(untouched.join("SKILL.md"), "user content").unwrap();

    DefaultSkillService::new(templates).inject_pi_skills_to_agent_root(&agent_root, "1.2.3");

    let skills_root = agent_root.join("skills");
    let published = skills_root.join("ccpanes-pi-portable").join("SKILL.md");
    assert!(published.is_file());
    assert!(fs::read_to_string(published)
        .unwrap()
        .contains("Rendered directly from bundled templates."));
    assert!(!skills_root.join("ccpanes-pi-needs-mcp").exists());
    assert!(!skills_root.join("ccpanes-native-only").exists());
    assert!(!skills_root.join("ccpanes-legacy").exists());
    assert_eq!(
        fs::read_to_string(preserved.join("SKILL.md")).unwrap(),
        "user ccpanes content"
    );
    assert_eq!(
        fs::read_to_string(untouched.join("SKILL.md")).unwrap(),
        "user content"
    );
    assert_eq!(
        fs::read_to_string(skills_root.join(VERSION_FILE_NAME)).unwrap(),
        "1.2.3"
    );
    remove_dir(&root);
}

#[test]
fn pi_shared_skill_root_is_excluded_from_prefix_cleanup() {
    let registry = CliToolRegistry::with_builtin_adapters();

    assert!(!should_cleanup_skill_root(&registry, "pi"));
    assert!(should_cleanup_skill_root(&registry, "codex"));
}

#[test]
fn test_materialize_with_missing_manifest_reports_error() {
    let svc = DefaultSkillService::new(PathBuf::from("/nonexistent/path"));
    let target = unique_temp_dir("materialize-missing");
    let result = svc.materialize_managed_bundle(&target, "0.0.0");
    assert!(result.is_err());
    remove_dir(&target);
}
