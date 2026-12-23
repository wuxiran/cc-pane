use crate::CliToolRegistry;

/// 前端静态兜底（web 模式 / 测试）直接 import 这份 JSON；它必须与注册表的输出逐字段一致。
/// 改了某个 adapter 的描述，把本测试失败时打印的 JSON 写回该文件即可。
const WEB_FALLBACK_JSON: &str = include_str!("../../web/lib/cliInjectionProfiles.json");

#[test]
fn web_fallback_matches_registry_profiles() {
    let registry = CliToolRegistry::with_builtin_adapters();
    let actual = serde_json::to_value(registry.injection_profiles()).unwrap();
    let expected: serde_json::Value = serde_json::from_str(WEB_FALLBACK_JSON).unwrap();
    assert_eq!(
        expected,
        actual,
        "web/lib/cliInjectionProfiles.json is stale; replace it with:\n{}",
        serde_json::to_string_pretty(&actual).unwrap()
    );
}

/// docs/113：只有本机的 Claude / Codex 能用 hub 投递（它们对用户自己配置的同名条目去重）。
#[test]
fn hub_delivery_rule_reads_profile() {
    let registry = CliToolRegistry::with_builtin_adapters();
    let profile = |id: &str| registry.get(id).unwrap().injection_profile();
    assert!(profile("claude").hub_delivery_supported("local"));
    assert!(profile("codex").hub_delivery_supported("local"));
    assert!(!profile("claude").hub_delivery_supported("wsl"));
    assert!(!profile("codex").hub_delivery_supported("ssh"));
    for other in ["gemini", "opencode", "pi", "jcode", "cursor"] {
        assert!(!profile(other).hub_delivery_supported("local"), "{other}");
    }
}

#[test]
fn remote_rule_reads_profile() {
    let registry = CliToolRegistry::with_builtin_adapters();
    let profile = |id: &str| registry.get(id).unwrap().injection_profile();
    assert!(profile("claude").remote_mcp_supported("sse", true, "local"));
    assert!(profile("codex").remote_mcp_supported("http", true, "local"));
    assert!(!profile("codex").remote_mcp_supported("sse", false, "local"));
    // docs/110 批 2：jcode 放开 http/sse，opencode / pi / omp 放开请求头，antigravity 无 SSE
    assert!(profile("jcode").remote_mcp_supported("sse", true, "local"));
    assert!(profile("opencode").remote_mcp_supported("http", true, "local"));
    assert!(!profile("opencode").remote_mcp_supported("sse", false, "local"));
    assert!(profile("pi").remote_mcp_supported("http", true, "local"));
    assert!(profile("kimi").remote_mcp_supported("sse", true, "local"));
    assert!(!profile("antigravity").remote_mcp_supported("sse", false, "local"));
    // WSL：Claude 的每会话文件带得上请求头与 SSE，其余 CLI 只到无头 HTTP
    assert!(profile("claude").remote_mcp_supported("http", true, "wsl"));
    assert!(profile("claude").remote_mcp_supported("sse", false, "wsl"));
    for other in ["codex", "opencode"] {
        assert!(profile(other).remote_mcp_supported("http", false, "wsl"));
        assert!(!profile(other).remote_mcp_supported("http", true, "wsl"));
        assert!(!profile(other).remote_mcp_supported("sse", false, "wsl"));
    }
    assert!(!profile("claude").remote_mcp_supported("http", true, "ssh"));
    assert!(profile("gemini").remote_mcp_supported("http", false, "local"));
}
