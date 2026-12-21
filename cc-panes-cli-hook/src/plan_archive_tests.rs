use super::*;

#[test]
fn extracts_full_tag() {
    let content = r#"<!-- ccpanes-plan
intent: 测试 intent
tags: [a, b, "c"]
scope: [crate/x, crate/y]
risk: low
followups: 下次接 X
-->

# Plan title
hello
"#;
    let tag = extract_plan_tag(content).expect("tag should exist");
    assert_eq!(tag.intent.as_deref(), Some("测试 intent"));
    assert_eq!(tag.tags, vec!["a", "b", "c"]);
    assert_eq!(tag.scope, vec!["crate/x", "crate/y"]);
    assert_eq!(tag.risk.as_deref(), Some("low"));
    assert_eq!(tag.followups.as_deref(), Some("下次接 X"));
}

#[test]
fn returns_none_when_tag_missing() {
    assert!(extract_plan_tag("# Plan\nno tag here").is_none());
}

#[test]
fn returns_none_when_close_marker_missing() {
    let content = r#"<!-- ccpanes-plan
intent: foo

# Plan
"#;
    assert!(extract_plan_tag(content).is_none());
}

#[test]
fn fallback_parses_yaml_broken_body() {
    // intent 写了一个 YAML 中视为 list 起始的字符，导致 yaml 解析失败 → 走 fallback
    let content = r#"<!-- ccpanes-plan
intent: { unclosed
tags: a, b
-->
"#;
    let tag = extract_plan_tag(content).expect("fallback should still work");
    assert!(tag.intent.is_some()); // intent 字符串照样收下
    assert_eq!(tag.tags, vec!["a", "b"]);
}

#[test]
fn fallback_inline_array_handles_quoted_commas() {
    let content = r#"<!-- ccpanes-plan
intent: { unclosed
tags: ["a,b", c]
-->
"#;
    let tag = extract_plan_tag(content).expect("fallback should still work");
    assert_eq!(tag.tags, vec!["a,b", "c"]);
}

#[test]
fn missing_individual_field_keeps_others() {
    let content = r#"<!-- ccpanes-plan
intent: only intent
-->
"#;
    let tag = extract_plan_tag(content).unwrap();
    assert_eq!(tag.intent.as_deref(), Some("only intent"));
    assert!(tag.tags.is_empty());
    assert!(tag.scope.is_empty());
    assert!(tag.risk.is_none());
    assert!(tag.followups.is_none());
}

#[test]
fn clamps_intent_length() {
    let long = "x".repeat(500);
    let content = format!("<!-- ccpanes-plan\nintent: {}\n-->\n", long);
    let tag = extract_plan_tag(&content).unwrap();
    assert_eq!(tag.intent.unwrap().chars().count(), INTENT_MAX_CHARS);
}

#[test]
fn clamps_tags_count_and_item_length() {
    let many: Vec<String> = (0..20).map(|i| format!("tag{}", i)).collect();
    let tags_line = format!("[{}]", many.join(", "));
    let content = format!("<!-- ccpanes-plan\nintent: x\ntags: {}\n-->\n", tags_line);
    let tag = extract_plan_tag(&content).unwrap();
    assert_eq!(tag.tags.len(), TAG_MAX_ITEMS);
}

#[test]
fn rejects_unknown_risk() {
    let content = r#"<!-- ccpanes-plan
intent: x
risk: extreme
-->
"#;
    let tag = extract_plan_tag(content).unwrap();
    assert!(tag.risk.is_none());
}

#[test]
fn ignores_tag_after_scan_window() {
    let mut filler = String::new();
    for _ in 0..TAG_SCAN_MAX_LINES + 10 {
        filler.push_str("filler line\n");
    }
    let content = format!("{}<!-- ccpanes-plan\nintent: late\n-->\n", filler);
    assert!(extract_plan_tag(&content).is_none());
}

/// 关键回归：plan 第一行超过 TAG_SCAN_MAX_BYTES（64KB）时，read_plan_head_bounded
/// 必须直接 return None，不能把整个文件载入内存。
#[test]
fn read_plan_head_bounded_rejects_huge_single_line() {
    use std::io::Write;
    let tmp = std::env::temp_dir().join(format!("ccpanes-plan-test-{}.md", std::process::id()));
    let mut f = fs::File::create(&tmp).unwrap();
    let big = "x".repeat(TAG_SCAN_MAX_BYTES + 1024);
    writeln!(f, "{}", big).unwrap();
    writeln!(f, "<!-- ccpanes-plan\nintent: should_not_see\n-->").unwrap();
    drop(f);

    let result = read_plan_head_bounded(tmp.to_str().unwrap());
    // 超过单行字节预算 → None
    assert!(result.is_none());
    let _ = fs::remove_file(&tmp);
}

#[test]
fn read_plan_head_bounded_returns_content_within_budget() {
    use std::io::Write;
    let tmp = std::env::temp_dir().join(format!("ccpanes-plan-test-ok-{}.md", std::process::id()));
    let mut f = fs::File::create(&tmp).unwrap();
    writeln!(f, "<!-- ccpanes-plan").unwrap();
    writeln!(f, "intent: hello").unwrap();
    writeln!(f, "-->").unwrap();
    writeln!(f, "# Plan body").unwrap();
    drop(f);

    let result = read_plan_head_bounded(tmp.to_str().unwrap()).unwrap();
    assert!(result.contains("intent: hello"));
    let tag = extract_plan_tag(&result).unwrap();
    assert_eq!(tag.intent.as_deref(), Some("hello"));
    let _ = fs::remove_file(&tmp);
}

#[test]
fn read_plan_head_bounded_accepts_exact_byte_budget_at_eof() {
    use std::io::Write;
    let tmp =
        std::env::temp_dir().join(format!("ccpanes-plan-test-exact-{}.md", std::process::id()));
    let mut f = fs::File::create(&tmp).unwrap();
    write!(f, "{}", "x".repeat(TAG_SCAN_MAX_BYTES)).unwrap();
    drop(f);

    let result = read_plan_head_bounded(tmp.to_str().unwrap()).unwrap();
    assert_eq!(result.len(), TAG_SCAN_MAX_BYTES);
    let _ = fs::remove_file(&tmp);
}

#[test]
fn read_plan_head_bounded_rejects_invalid_utf8() {
    use std::io::Write;
    let tmp =
        std::env::temp_dir().join(format!("ccpanes-plan-test-utf8-{}.md", std::process::id()));
    let mut f = fs::File::create(&tmp).unwrap();
    f.write_all(&[0xff, 0xfe, b'\n']).unwrap();
    drop(f);

    assert!(read_plan_head_bounded(tmp.to_str().unwrap()).is_none());
    let _ = fs::remove_file(&tmp);
}

#[cfg(unix)]
#[test]
fn archive_dir_candidates_reject_windows_path_on_unix() {
    let data = Path::new("/tmp/data");
    assert!(archive_dir_candidates(Some(r"C:\repo"), Some("relative/repo"), data).is_empty());
    assert_eq!(
        archive_dir_candidates(None, Some("/tmp/repo"), data),
        vec![
            cc_panes_paths::project_cache_dir_in(data, Path::new("/tmp/repo")).join("plans"),
            PathBuf::from("/tmp/repo/.ccpanes/.cache/plans"),
        ]
    );
}

#[test]
fn archive_dir_candidates_prefer_workspace_dir_then_machine_cache_then_project() {
    #[cfg(windows)]
    let (ws, project, data) = (
        r"C:\Users\me\.cc-panes\workspaces\team\plans",
        r"D:\repo",
        Path::new(r"C:\Users\me\.cc-panes"),
    );
    #[cfg(not(windows))]
    let (ws, project, data) = (
        "/home/me/.cc-panes/workspaces/team/plans",
        "/srv/repo",
        Path::new("/home/me/.cc-panes"),
    );

    let candidates = archive_dir_candidates(Some(ws), Some(project), data);
    assert_eq!(candidates.len(), 3);
    assert_eq!(candidates[0], PathBuf::from(ws));
    assert_eq!(
        candidates[1],
        cc_panes_paths::project_cache_dir_in(data, Path::new(project)).join("plans")
    );
    assert!(candidates[1].starts_with(data.join("project-cache")));
    assert_eq!(
        candidates[2],
        PathBuf::from(project)
            .join(".ccpanes")
            .join(".cache")
            .join("plans")
    );
    // 旧位置 <project>/.ccpanes/plans 不再是写入候选
    assert!(candidates
        .iter()
        .all(|c| !c.ends_with(Path::new(".ccpanes").join("plans"))));
    assert!(archive_dir_candidates(None, None, data).is_empty());
}

#[test]
fn claude_plans_dir_follows_claude_config_dir() {
    assert_eq!(
        claude_plans_dir_from(
            Some(PathBuf::from("/data/login-accounts/claude-x")),
            Some(PathBuf::from("/home/u"))
        ),
        Some(PathBuf::from("/data/login-accounts/claude-x/plans"))
    );
    assert_eq!(
        claude_plans_dir_from(Some(PathBuf::new()), Some(PathBuf::from("/home/u"))),
        Some(PathBuf::from("/home/u/.claude/plans"))
    );
    assert_eq!(
        claude_plans_dir_from(None, Some(PathBuf::from("/home/u"))),
        Some(PathBuf::from("/home/u/.claude/plans"))
    );
    assert_eq!(claude_plans_dir_from(None, None), None);
}
