//! docs/124 sessions 组：每个小能力都有「不支持」的默认值，没登记的 CLI 整个返回 `None`。
//! 这里逐个 CLI 写明现状，新增 CLI 或能力变化都必须改这张表。
use super::*;

fn abilities(cli: &str) -> String {
    let Some(store) = store(cli) else {
        return "-".to_string();
    };
    let abilities = [
        ("list", store.lister().is_some()),
        ("index", store.index_reader().is_some()),
        ("transcript", store.transcript_reader().is_some()),
        ("context", store.context_reader().is_some()),
        ("cost", store.cost_reader().is_some()),
        ("usage", store.usage_scanner().is_some()),
    ]
    .into_iter()
    .filter(|(_, on)| *on)
    .map(|(name, _)| name)
    .collect::<Vec<_>>()
    .join(" ");
    if abilities.is_empty() {
        "login-only".to_string()
    } else {
        abilities
    }
}

#[test]
fn every_cli_states_its_session_support() {
    // `-` = 没有登记；`login-only` = 只登记了登录状态，读不了会话。
    let expected: &[(&str, &str)] = &[
        ("claude", "list index transcript context cost usage"),
        ("codex", "list index transcript context cost usage"),
        ("gemini", "usage"),
        ("kimi", "-"),
        ("opencode", "list usage"),
        ("cursor", "list"),
        ("grok", "transcript usage"),
        ("pi", "index context usage"),
        ("omp", "index context usage"),
        ("jcode", "-"),
        ("antigravity", "login-only"),
        ("kiro", "-"),
        ("fx", "-"),
        ("muse", "-"),
        ("freehand", "list"),
    ];
    let registered: Vec<&str> = cc_cli_adapters::builtin_registry()
        .list_tools()
        .iter()
        .map(|tool| tool.id.as_str())
        .collect();
    let actual: Vec<(&str, String)> = registered
        .iter()
        .map(|cli| (*cli, abilities(cli)))
        .collect();
    let expected: Vec<(&str, String)> = expected
        .iter()
        .map(|(cli, abilities)| (*cli, abilities.to_string()))
        .collect();
    assert_eq!(actual, expected, "新增 CLI 或能力变化时更新这张表");
    for store in stores() {
        assert!(registered.contains(&store.id()), "{}", store.id());
    }
}
