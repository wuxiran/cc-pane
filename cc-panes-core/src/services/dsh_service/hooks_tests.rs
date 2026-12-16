use super::*;
use std::path::PathBuf;

fn parsed() -> serde_json::Value {
    let binary = PathBuf::from("D:/bin/cc-panes-cli-hook.exe");
    serde_json::from_str(&build_hooks_json(&binary)).unwrap()
}

#[test]
fn only_bridge_supported_events_are_emitted() {
    // 桥的事件覆盖面就是这 6 条。多写的会被 warning 跳过——
    // 一个永远不触发的 hook 躺在配置里比它不存在更难排查。
    let hooks = parsed();
    let events: Vec<&String> = hooks["hooks"].as_object().unwrap().keys().collect();
    let mut sorted = events.clone();
    sorted.sort();
    assert_eq!(
        sorted,
        vec![
            "PostToolUse",
            "PreToolUse",
            "SessionStart",
            "Stop",
            "UserPromptSubmit"
        ]
    );
}

#[test]
fn unsupported_events_never_appear() {
    // 这 5 个不在桥的映射表里。若哪天 dsh 加了支持，是往
    // BRIDGED_HOOKS 里加行，而不是让它们悄悄漏进来。
    let text = build_hooks_json(&PathBuf::from("/bin/hook"));
    for event in [
        "PreCompact",
        "Notification",
        "StopFailure",
        "SessionEnd",
        "PermissionRequest",
    ] {
        assert!(!text.contains(event), "{event} should not be emitted");
    }
}

#[test]
fn session_start_carries_both_matchers() {
    let hooks = parsed();
    let entries = hooks["hooks"]["SessionStart"].as_array().unwrap();
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0]["matcher"], "startup");
    assert_eq!(entries[1]["matcher"], "resume|compact");
}

#[test]
fn matcherless_events_omit_the_key() {
    let hooks = parsed();
    let entry = &hooks["hooks"]["Stop"][0];
    assert!(entry.get("matcher").is_none());
}

#[test]
fn commands_are_guarded_so_a_missing_binary_is_not_an_error() {
    // 守卫是共享实现（cc-cli-adapters），这里断言我们确实用了它：
    // 没有守卫时二进制缺失会让每个 hook 都报错刷屏。
    let hooks = parsed();
    let command = hooks["hooks"]["Stop"][0]["hooks"][0]["command"]
        .as_str()
        .unwrap();
    if cfg!(windows) {
        assert!(command.starts_with("if exist "), "{command}");
    } else {
        assert!(command.starts_with("if [ -x "), "{command}");
    }
    assert!(command.contains("turn-end"));
}

#[test]
fn every_hook_declares_command_type_and_timeout() {
    let hooks = parsed();
    for (event, entries) in hooks["hooks"].as_object().unwrap() {
        for entry in entries.as_array().unwrap() {
            let hook = &entry["hooks"][0];
            assert_eq!(hook["type"], "command", "{event}");
            assert!(hook["timeout"].as_u64().unwrap() > 0, "{event}");
        }
    }
}
