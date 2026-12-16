use super::*;
use crate::codex::tests::test_context;
use crate::CliToolAdapter;

#[test]
fn build_command_selects_explicit_open_ai_provider() {
    let adapter = CodexAdapter::new();
    let mut ctx = test_context(Some("codex-test"));
    ctx.provider = Some(crate::CliProvider {
        id: "provider/ai".to_string(),
        name: "ai".to_string(),
        provider_type: "open_ai".to_string(),
        api_key: Some("secret-provider-key".to_string()),
        base_url: Some("https://provider.example/v1".to_string()),
        ..Default::default()
    });

    let result = adapter.build_command(&ctx).unwrap();

    assert!(result
        .args
        .iter()
        .any(|arg| { arg == "model_provider=\"ccpanes_provider_ai\"" }));
    assert!(result.args.iter().any(|arg| {
        arg == "model_providers.ccpanes_provider_ai.base_url=\"https://provider.example/v1\""
    }));
    assert!(result.args.iter().any(|arg| {
        arg == "model_providers.ccpanes_provider_ai.env_key=\"CCPANES_CODEX_API_KEY\""
    }));
    assert!(result
        .args
        .iter()
        .any(|arg| { arg == "model_providers.ccpanes_provider_ai.wire_api=\"responses\"" }));
    assert_eq!(
        result
            .env_inject
            .get("CCPANES_CODEX_API_KEY")
            .map(String::as_str),
        Some("secret-provider-key")
    );
    assert!(!result
        .args
        .iter()
        .any(|arg| arg.contains("secret-provider-key")));
}

#[test]
fn build_command_turns_off_analytics_only_when_asked() {
    let adapter = CodexAdapter::new();
    let mut ctx = test_context(Some("codex-test"));
    let provider = crate::CliProvider {
        id: "relay".to_string(),
        name: "relay".to_string(),
        provider_type: "local_gateway".to_string(),
        api_key: Some("k".to_string()),
        disable_telemetry: true,
        ..Default::default()
    };
    ctx.provider = Some(provider.clone());
    let on = adapter.build_command(&ctx).unwrap();
    let pos = on
        .args
        .iter()
        .position(|arg| arg == CODEX_ANALYTICS_OFF)
        .expect("analytics override present (any provider type)");
    assert_eq!(on.args[pos - 1], "-c");

    ctx.provider = Some(crate::CliProvider {
        disable_telemetry: false,
        ..provider
    });
    let off = adapter.build_command(&ctx).unwrap();
    assert!(!off.args.iter().any(|arg| arg.starts_with("analytics.")));
    ctx.provider = None;
    let none = adapter.build_command(&ctx).unwrap();
    assert!(!none.args.iter().any(|arg| arg.starts_with("analytics.")));
}

#[test]
fn build_command_leaves_login_account_without_key_or_endpoint_to_codex_own_login() {
    let adapter = CodexAdapter::new();
    let mut ctx = test_context(Some("codex-test"));
    ctx.provider = Some(crate::CliProvider {
        id: "provider/ai".to_string(),
        name: "ai".to_string(),
        provider_type: "open_ai".to_string(),
        config_dir: Some("/accounts/codex-work".to_string()),
        ..Default::default()
    });

    let result = adapter.build_command(&ctx).unwrap();

    assert!(!result
        .args
        .iter()
        .any(|arg| arg.starts_with("model_provider")));
    assert!(!result.env_inject.contains_key("CCPANES_CODEX_API_KEY"));
}

#[test]
fn build_command_honors_chat_wire_api_override() {
    // issue #46：只实现 /chat/completions 的中转需要能覆盖 wire_api
    let adapter = CodexAdapter::new();
    let mut ctx = test_context(Some("codex-test"));
    ctx.provider = Some(crate::CliProvider {
        id: "provider/ai".to_string(),
        name: "ai".to_string(),
        provider_type: "open_ai".to_string(),
        api_key: Some("secret-provider-key".to_string()),
        base_url: Some("https://provider.example/v1".to_string()),
        codex_wire_api: Some("chat".to_string()),
        ..Default::default()
    });

    let result = adapter.build_command(&ctx).unwrap();

    assert!(result
        .args
        .iter()
        .any(|arg| { arg == "model_providers.ccpanes_provider_ai.wire_api=\"chat\"" }));
    assert!(!result
        .args
        .iter()
        .any(|arg| { arg == "model_providers.ccpanes_provider_ai.wire_api=\"responses\"" }));
}

#[test]
fn build_command_leaves_local_codex_provider_untouched_without_selection() {
    let adapter = CodexAdapter::new();
    let ctx = test_context(Some("codex-test"));

    let result = adapter.build_command(&ctx).unwrap();

    assert!(!result
        .args
        .iter()
        .any(|arg| arg.starts_with("model_provider=")));
    assert!(!result.env_inject.contains_key("CCPANES_CODEX_API_KEY"));
}

#[test]
fn developer_instructions_override_uses_codex_cli_config() {
    let mut args = Vec::new();

    CodexAdapter::push_developer_instructions_override(&mut args, "CC-Panes launch profile skill");

    assert_eq!(
        args,
        vec![
            "-c",
            "developer_instructions=\"CC-Panes launch profile skill\""
        ]
    );
}

fn screen_mode_args(screen_mode: Option<&str>) -> Vec<String> {
    let adapter = CodexAdapter::new();
    let mut ctx = test_context(Some("/opt/codex-next/bin/codex"));
    if let Some(mode) = screen_mode {
        ctx.adapter_options
            .insert("screenMode".to_string(), serde_json::json!(mode));
    }
    adapter.build_command(&ctx).unwrap().args
}

#[test]
fn build_command_injects_fullscreen_screen_mode_before_resume_by_default() {
    let args = screen_mode_args(None);

    let mode_pos = args
        .iter()
        .position(|arg| arg == "tui.fullscreen_transcript=true")
        .expect("screen mode override present");
    assert_eq!(args[mode_pos - 1], "-c");
    let resume_pos = args
        .iter()
        .position(|arg| arg == "resume")
        .expect("resume subcommand present");
    assert!(mode_pos < resume_pos, "-c must precede resume subcommand");
}

fn perf_args(lightweight: Option<bool>, low_spec: Option<bool>) -> Vec<String> {
    let adapter = CodexAdapter::new();
    let mut ctx = test_context(Some("/opt/codex-next/bin/codex"));
    if let Some(value) = lightweight {
        ctx.adapter_options.insert(
            crate::CODEX_LIGHTWEIGHT_OPTION.to_string(),
            serde_json::json!(value),
        );
    }
    if let Some(value) = low_spec {
        ctx.adapter_options.insert(
            crate::CODEX_LOW_SPEC_OPTION.to_string(),
            serde_json::json!(value),
        );
    }
    adapter.build_command(&ctx).unwrap().args
}

#[test]
fn build_command_lightweight_option_disables_animations_and_auto_recap_before_resume() {
    let args = perf_args(Some(true), None);

    let anim_pos = args
        .iter()
        .position(|arg| arg == "tui.animations=false")
        .expect("animations override present");
    assert_eq!(args[anim_pos - 1], "-c");
    let recap_pos = args
        .iter()
        .position(|arg| arg == "tui.auto_recap=false")
        .expect("auto_recap override present");
    assert_eq!(args[recap_pos - 1], "-c");
    let resume_pos = args.iter().position(|arg| arg == "resume").unwrap();
    assert!(anim_pos < resume_pos && recap_pos < resume_pos);
    assert!(!args
        .iter()
        .any(|arg| arg.starts_with("agents.max_concurrent_threads_per_session")));
}

#[test]
fn build_command_low_spec_option_caps_agent_threads() {
    let args = perf_args(None, Some(true));

    assert!(args
        .iter()
        .any(|arg| arg == "agents.max_concurrent_threads_per_session=2"));
    assert!(!args.iter().any(|arg| arg.starts_with("tui.animations")));
}

#[test]
fn build_command_without_perf_options_or_with_false_injects_nothing() {
    for args in [perf_args(None, None), perf_args(Some(false), Some(false))] {
        assert!(!args.iter().any(|arg| arg.starts_with("tui.animations")));
        assert!(!args.iter().any(|arg| arg.starts_with("tui.auto_recap")));
        assert!(!args
            .iter()
            .any(|arg| arg.starts_with("agents.max_concurrent_threads_per_session")));
    }
}

/// 决策回归：并行度环境靠 Codex 默认 `inherit="all"` 进 shell 工具，绝不用
/// `-c shell_environment_policy.set.*` 再写一遍（见 push_tui_perf_overrides 文档）。
#[test]
fn build_command_never_emits_shell_environment_policy_overrides() {
    for args in [perf_args(None, None), perf_args(Some(true), Some(true))] {
        assert!(
            !args
                .iter()
                .any(|arg| arg.contains("shell_environment_policy")),
            "unexpected shell_environment_policy override in {args:?}"
        );
    }
}

#[test]
fn build_command_screen_mode_option_variants() {
    // (screenMode 选项, 期望注入的 override；None = 不注入)
    let cases = [
        // 显式选项覆盖默认
        ("scrollback", Some("tui.fullscreen_transcript=false")),
        // inherit 跳过注入
        ("inherit", None),
        // 非法值回落 fullscreen
        ("bogus", Some("tui.fullscreen_transcript=true")),
    ];
    for (mode, expected) in cases {
        let args = screen_mode_args(Some(mode));
        match expected {
            Some(arg) => assert!(args.iter().any(|a| a == arg), "{mode}: {args:?}"),
            None => assert!(
                !args
                    .iter()
                    .any(|a| a.starts_with("tui.fullscreen_transcript")),
                "{mode}: {args:?}"
            ),
        }
    }
}

#[test]
fn yolo_mode_arg_uses_codex_bypass_flag() {
    let mut args = Vec::new();

    CodexAdapter::push_yolo_mode_arg(&mut args);

    assert_eq!(
        args,
        vec!["--dangerously-bypass-approvals-and-sandbox".to_string()]
    );
}
