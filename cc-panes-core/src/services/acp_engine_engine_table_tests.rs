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

#[test]
fn custom_claude_command_becomes_the_adapter_executable() {
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("my-claude.exe");
    std::fs::write(&program, "").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let (key, value) = cli_executable_env("claude", program.to_str().unwrap()).unwrap();
    assert_eq!(key, "CLAUDE_CODE_EXECUTABLE");
    assert!(value.ends_with("my-claude.exe"));
    let missing = dir.path().join("missing");
    assert!(cli_executable_env("claude", missing.to_str().unwrap()).is_none());
    // 没声明变量的 CLI、没有适配器的引擎都不注入。
    for other in ["codex", "dsh"] {
        assert!(cli_executable_env(other, program.to_str().unwrap()).is_none());
    }
}
