use super::*;
use serde_json::json;

fn tool(server: &str, name: &str, description: &str) -> HubTool {
    HubTool {
        server: server.to_string(),
        name: name.to_string(),
        description: description.to_string(),
        input_schema: json!({"type": "object"}),
    }
}

fn catalog() -> Vec<HubTool> {
    vec![
        tool(
            "chrome-devtools",
            "take_screenshot",
            "Take a screenshot of the page. Long text.",
        ),
        tool(
            "chrome-devtools",
            "navigate_page",
            "Navigate the selected page to a URL.",
        ),
        tool(
            "github",
            "create_issue",
            "Create a new issue in a repository.",
        ),
        tool("github", "list_issues", "List issues in a repository."),
        tool("memory", "recall", "从记忆库检索相关条目。"),
    ]
}

#[test]
fn exact_name_ranks_first() {
    let found = search(&catalog(), "create_issue", None);
    assert_eq!(found[0].tool, "create_issue");
    assert_eq!(found[0].server, "github");
}

#[test]
fn keyword_matches_name_and_description() {
    let found = search(&catalog(), "screenshot", None);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].tool, "take_screenshot");
    assert_eq!(found[0].summary, "Take a screenshot of the page.");
}

#[test]
fn server_name_matches() {
    let found = search(&catalog(), "github", None);
    let names: Vec<_> = found.iter().map(|m| m.tool.as_str()).collect();
    assert_eq!(names, vec!["create_issue", "list_issues"]);
}

#[test]
fn fuzzy_subsequence_on_name() {
    let found = search(&catalog(), "navpg", None);
    assert_eq!(found[0].tool, "navigate_page");
}

#[test]
fn multi_word_needs_half_the_words() {
    // "send email" 一个都不命中 → 空，而不是返回所有工具
    assert!(search(&catalog(), "send email", None).is_empty());
    // "issue repository" 两个都命中 github 工具
    assert_eq!(search(&catalog(), "issue repository", None).len(), 2);
}

#[test]
fn cjk_substring_matches() {
    let found = search(&catalog(), "记忆", None);
    assert_eq!(found[0].tool, "recall");
}

#[test]
fn empty_query_lists_all_with_limit() {
    assert_eq!(search(&catalog(), "", None).len(), 5);
    assert_eq!(search(&catalog(), "  ", Some(2)).len(), 2);
    assert_eq!(search(&catalog(), "", Some(0)).len(), 1);
}

#[test]
fn summarize_cuts_first_sentence_and_length() {
    assert_eq!(summarize("Uses v1.2 now. Then more."), "Uses v1.2 now.");
    assert_eq!(summarize("第一句。第二句"), "第一句。");
    assert_eq!(summarize("line one\nline two"), "line one");
    let long = "a".repeat(400);
    assert_eq!(summarize(&long).chars().count(), SUMMARY_MAX_CHARS);
}
