use super::*;

/// 新增引擎（适配器声明了 ACP，或加进 EXTRA_ENGINES）必须排进展示顺序，否则列表里看不到。
#[test]
fn every_engine_is_listed_exactly_once() {
    let mut declared: Vec<&str> = descriptor::ALL
        .iter()
        .filter(|cli| cli.acp.is_some())
        .map(|cli| cli.id)
        .chain(EXTRA_ENGINES.iter().map(|engine| engine.id))
        .collect();
    let mut listed = ENGINE_ORDER.to_vec();
    declared.sort_unstable();
    listed.sort_unstable();
    assert_eq!(declared, listed);
}

#[test]
fn registry_ids_map_to_built_in_engines() {
    for (registry_id, engine) in [
        ("claude-acp", "claude"),
        ("codex-acp", "codex"),
        ("gemini", "gemini"),
        ("qwen-code", "qwen"),
        ("opencode", "opencode"),
        ("github-copilot-cli", "copilot"),
        ("cursor", "cursor"),
        ("kimi", "kimi"),
        ("pi-acp", "pi"),
        ("grok-build", "grok"),
        ("kiro", "kiro"),
        ("muse-code", "muse"),
        ("antigravity-acp", "antigravity"),
    ] {
        assert_eq!(built_in_engine_for_registry_id(registry_id), Some(engine));
    }
    // 引擎 id 不等于注册表 id；没登记的不算内置
    for other in ["claude", "jcode", "fx", "dsh", "goose"] {
        assert_eq!(built_in_engine_for_registry_id(other), None, "{other}");
    }
}
