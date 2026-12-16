use super::*;
use std::fs;

#[test]
fn jsonc_comments_and_trailing_commas_are_tolerated() {
    let text = r#"{
            // line comment with "quote"
            "mcp": { /* block */ "a": { "command": ["x // not a comment"], }, },
            "url": "http://h/*keep*/",
        }"#;
    let value = parse_jsonc(text).expect("parses");
    assert_eq!(value["mcp"]["a"]["command"][0], "x // not a comment");
    assert_eq!(value["url"], "http://h/*keep*/");
}

#[test]
fn project_walk_stops_at_git_root() {
    let root = tempfile::tempdir().unwrap();
    let repo = root.path().join("repo");
    let nested = repo.join("pkg").join("web");
    fs::create_dir_all(&nested).unwrap();
    fs::create_dir_all(repo.join(".git")).unwrap();
    // 仓库外的配置不属于这个项目
    fs::write(
        root.path().join("opencode.json"),
        r#"{"mcp":{"outside":{"type":"local","command":["x"]}}}"#,
    )
    .unwrap();
    fs::write(
        repo.join("opencode.jsonc"),
        "{\"mcp\":{\"repo-level\":{\"type\":\"local\",\"command\":[\"x\"]},}}",
    )
    .unwrap();
    fs::create_dir_all(nested.join(".opencode")).unwrap();
    fs::write(
        nested.join(".opencode").join("opencode.json"),
        r#"{"mcp":{"dot-dir":{"type":"remote","url":"http://x"},"not-a-server":true}}"#,
    )
    .unwrap();
    let names = discover_server_names(&nested);
    assert!(names.contains("repo-level"));
    assert!(names.contains("dot-dir"));
    assert!(!names.contains("outside"));
    assert!(!names.contains("not-a-server"));
}

#[test]
fn existing_content_is_merged_and_unparseable_content_is_kept() {
    let root = tempfile::tempdir().unwrap();
    let repo = root.path().join("repo");
    fs::create_dir_all(repo.join(".git")).unwrap();
    fs::write(
        repo.join("opencode.json"),
        r#"{"mcp":{"user":{"type":"local","command":["u"]},"kept":{"type":"local","command":["k"]},"ours":{"type":"local","command":["o"]}}}"#,
    )
    .unwrap();
    let mut ctx = crate::tests_support::bare_context(root.path());
    let injected = BTreeSet::from(["ours".to_string()]);
    assert!(isolation_content(&ctx, &repo, &injected, None).is_none());

    ctx.disable_unlisted_mcp_servers = true;
    ctx.allowed_mcp_server_ids = vec!["kept".to_string()];
    let content = isolation_content(&ctx, &repo, &injected, Some(r#"{"theme":"x"}"#)).unwrap();
    let value: Value = serde_json::from_str(&content).unwrap();
    assert_eq!(value["theme"], "x");
    assert_eq!(value["mcp"]["user"]["enabled"], false);
    assert!(value["mcp"].get("kept").is_none());
    assert!(value["mcp"].get("ours").is_none());

    assert!(isolation_content(&ctx, &repo, &injected, Some("not json")).is_none());
}
