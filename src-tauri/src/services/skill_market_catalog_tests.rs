use super::*;

fn entry(id: &str, repo: Option<&str>, path: Option<&str>) -> SkillMarketEntry {
    SkillMarketEntry {
        id: id.to_string(),
        name: id.to_string(),
        repo: repo.map(str::to_string),
        path: path.map(str::to_string),
        ..SkillMarketEntry::default()
    }
}

#[test]
fn sanitize_skill_id_produces_folder_safe_ids() {
    assert_eq!(
        sanitize_skill_id("kepano/obsidian-skills/obsidian markdown"),
        "kepano-obsidian-skills-obsidian-markdown"
    );
    assert_eq!(sanitize_skill_id("..Hidden"), "hidden");
    assert_eq!(sanitize_skill_id("   "), "skill");
    assert_eq!(sanitize_skill_id("A__B..c"), "a__b..c");
    assert!(sanitize_skill_id(&"x".repeat(500)).len() <= 120);
}

#[test]
fn categorize_votes_by_keywords_with_specific_categories_first() {
    assert_eq!(
        categorize("pdf", Some("Extract text from PDF documents"), &[]),
        "docs"
    );
    assert_eq!(
        categorize("obsidian-markdown", Some("Notes with wikilinks"), &[]),
        "learning"
    );
    assert_eq!(
        categorize("小红书文案助手", Some("生成爆款文案"), &[]),
        "content"
    );
    assert_eq!(
        categorize(
            "webapp-testing",
            Some("Test web apps with Playwright code"),
            &[]
        ),
        "dev"
    );
    assert_eq!(categorize("mystery", None, &[]), "other");
}

#[test]
fn normalize_category_maps_legacy_and_falls_back_to_heuristic() {
    let e = entry("canvas-design", None, None);
    assert_eq!(normalize_category(Some("design-visual"), &e), "design");
    assert_eq!(normalize_category(Some("docs"), &e), "docs");
    assert_eq!(normalize_category(Some("weird"), &e), "design");
    assert_eq!(normalize_category(None, &entry("zzz", None, None)), "other");
}

#[test]
fn merge_drops_duplicates_by_id_or_repo_leaf() {
    let primary = vec![
        entry("pdf", Some("anthropics/skills"), Some("skills/pdf")),
        entry("custom", None, None),
    ];
    let secondary = vec![
        entry(
            "anthropics-skills-pdf",
            Some("Anthropics/Skills"),
            Some("pdf"),
        ),
        entry("custom", None, None),
        entry("xlsx", Some("anthropics/skills"), Some("skills/xlsx")),
    ];
    let merged = SkillMarketCatalog::merge(primary, secondary);
    let ids: Vec<_> = merged.iter().map(|e| e.id.as_str()).collect();
    assert_eq!(ids, vec!["pdf", "custom", "xlsx"]);
}

#[test]
fn filter_local_requires_all_tokens_case_insensitively() {
    let mut a = entry("pdf", None, None);
    a.description = Some("Extract text from PDF files".to_string());
    let mut b = entry("xlsx", None, None);
    b.tags = vec!["excel".to_string()];
    let entries = vec![a, b];
    let hits = SkillMarketCatalog::filter_local(&entries, "PDF text");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].id, "pdf");
    assert_eq!(SkillMarketCatalog::filter_local(&entries, "excel").len(), 1);
    assert_eq!(SkillMarketCatalog::filter_local(&entries, "  ").len(), 2);
    assert!(SkillMarketCatalog::filter_local(&entries, "pdf excel").is_empty());
}

#[test]
fn map_skills_sh_hits_builds_repo_entries_and_skips_non_github_sources() {
    let hits = vec![
        SkillsShHit {
            skill_id: "obsidian-markdown".to_string(),
            name: "obsidian markdown".to_string(),
            installs: Some(10),
            source: "kepano/obsidian-skills".to_string(),
        },
        SkillsShHit {
            skill_id: "obsidian-cli".to_string(),
            name: String::new(),
            installs: Some(99),
            source: "skills.volces.com".to_string(),
        },
        SkillsShHit {
            skill_id: "top".to_string(),
            name: "top".to_string(),
            installs: Some(500),
            source: "a/b".to_string(),
        },
    ];
    let entries = SkillMarketCatalog::map_skills_sh_hits(hits);
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0].id, "a-b-top");
    assert_eq!(entries[1].id, "kepano-obsidian-skills-obsidian-markdown");
    assert_eq!(entries[1].repo.as_deref(), Some("kepano/obsidian-skills"));
    assert_eq!(entries[1].repo_skill_leaf(), "obsidian-markdown");
    assert_eq!(entries[1].source, SKILL_SOURCE_SKILLS_SH);
    assert_eq!(
        entries[1].homepage_url.as_deref(),
        Some("https://skills.sh/kepano/obsidian-skills/obsidian-markdown")
    );
}

#[test]
fn percent_encode_query_handles_spaces_and_unicode() {
    assert_eq!(
        percent_encode_query("obsidian markdown"),
        "obsidian+markdown"
    );
    assert_eq!(
        percent_encode_query("小红书"),
        "%E5%B0%8F%E7%BA%A2%E4%B9%A6"
    );
    assert_eq!(percent_encode_query(" a&b "), "a%26b");
}

#[test]
fn extract_json_ld_description_reads_first_block_with_description() {
    let html = r#"<html><script type="application/ld+json">{"@type":"WebSite","name":"x"}</script>
        <script type="application/ld+json">{"@type":"SoftwareApplication","name":"pdf","description":"  Read PDFs.  "}</script></html>"#;
    assert_eq!(
        extract_json_ld_description(html).as_deref(),
        Some("Read PDFs.")
    );
    assert_eq!(extract_json_ld_description("<html></html>"), None);
    assert_eq!(
        extract_json_ld_description(r#"<script type="application/ld+json">{bad json</script>"#),
        None
    );
}
