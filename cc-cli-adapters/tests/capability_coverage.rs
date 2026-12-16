//! docs/124：discovery 与 events 两组的方法都有「不支持」的默认值，漏声明不会编译失败，
//! 只会悄悄变成不支持。这里逐个 CLI 写明现状：新增 CLI 或能力变化都必须改这张表。
//!
//! 其余各组另有守护：descriptor → `cli_descriptors.rs`；launch → `launch_args_tests.rs`、
//! `resume_id.rs`；injection → `injection_profile_honesty.rs`；sessions → core 的
//! `cli_sessions/coverage_tests.rs`。

use cc_cli_adapters::{CcPaneEvent, CliToolAdapter, CliToolRegistry, ToolMatcher};
use serde_json::json;
use std::path::Path;

fn events() -> [(&'static str, CcPaneEvent); 10] {
    [
        ("init", CcPaneEvent::SessionInit),
        ("resume", CcPaneEvent::SessionResume),
        ("end", CcPaneEvent::SessionEnd),
        ("prompt", CcPaneEvent::PromptBefore),
        ("tool-before", CcPaneEvent::ToolBefore(ToolMatcher::any())),
        ("tool-after", CcPaneEvent::ToolAfter(ToolMatcher::any())),
        ("turn-end", CcPaneEvent::TurnEnd),
        ("compact", CcPaneEvent::BeforeCompact),
        ("waiting", CcPaneEvent::WaitingInput),
        ("error", CcPaneEvent::Error),
    ]
}

fn names(flags: &[(&'static str, bool)]) -> String {
    let on: Vec<_> = flags
        .iter()
        .filter(|(_, on)| *on)
        .map(|(n, _)| *n)
        .collect();
    if on.is_empty() {
        "-".to_string()
    } else {
        on.join(" ")
    }
}

fn discovery(adapter: &dyn CliToolAdapter) -> String {
    names(&[
        ("skills", adapter.user_skills_dir().is_some()),
        ("project-skills", !adapter.project_skill_roots().is_empty()),
        (
            "mcp",
            adapter
                .user_mcp_config(Path::new("/ccpanes-data"))
                .is_some(),
        ),
    ])
}

fn native_events(adapter: &dyn CliToolAdapter) -> String {
    let flags = events().map(|(name, event)| (name, adapter.map_cc_pane_event(&event).is_some()));
    if flags.iter().all(|(_, on)| *on) {
        "all".to_string()
    } else {
        names(&flags)
    }
}

/// 事件的其余通道：项目 hook、载荷里读得出的内容、终端状态协议、权限审批。
fn channels(adapter: &dyn CliToolAdapter) -> String {
    // 覆盖各家的字段命名；新 CLI 用了别的名字时，在这里补上。
    let hook = adapter.decode_hook(&json!({
        "prompt": "p", "transcript_path": "/t", "last_assistant_message": "r",
        "tool_name": "Edit", "tool": "edit",
    }));
    names(&[
        ("project-hooks", !adapter.project_hooks().is_empty()),
        ("read-prompt", hook.prompt.is_some()),
        ("read-reply", hook.last_reply.is_some()),
        ("read-tool", hook.tool_name.is_some()),
        ("terminal-state", adapter.terminal_state().is_some()),
        (
            "permission",
            adapter.permission_request_capability().is_some(),
        ),
    ])
}

#[test]
fn every_cli_states_its_discovery_and_event_support() {
    // (CLI, 能读到的用户已有内容, 原生 hook 能映射的事件, 其余事件通道)
    let expected: &[(&str, &str, &str, &str)] = &[
        (
            "claude",
            "skills project-skills mcp",
            "all",
            "project-hooks read-prompt read-reply read-tool permission",
        ),
        (
            "codex",
            "skills project-skills mcp",
            "init resume prompt tool-after turn-end",
            "project-hooks read-prompt read-reply read-tool terminal-state",
        ),
        ("gemini", "skills project-skills mcp", "-", "-"),
        ("kimi", "skills project-skills mcp", "-", "-"),
        (
            "opencode",
            "skills project-skills mcp",
            "-",
            "project-hooks read-tool",
        ),
        ("cursor", "skills project-skills mcp", "-", "-"),
        (
            "grok",
            "skills project-skills mcp",
            "init resume end prompt tool-before tool-after turn-end waiting",
            "read-prompt read-reply read-tool",
        ),
        ("pi", "skills project-skills", "-", "-"),
        ("omp", "skills project-skills mcp", "-", "-"),
        ("jcode", "skills project-skills mcp", "-", "-"),
        (
            "antigravity",
            "skills project-skills mcp",
            "init prompt tool-after turn-end error",
            "project-hooks terminal-state",
        ),
        ("kiro", "skills mcp", "-", "-"),
        ("fx", "skills mcp", "-", "-"),
        ("muse", "skills mcp", "-", "-"),
        ("freehand", "skills project-skills mcp", "-", "-"),
    ];
    let registry = CliToolRegistry::with_builtin_adapters();
    let actual: Vec<(String, String, String, String)> = registry
        .list_tools()
        .iter()
        .map(|tool| {
            let adapter = registry.get(&tool.id).unwrap().as_ref();
            (
                tool.id.clone(),
                discovery(adapter),
                native_events(adapter),
                channels(adapter),
            )
        })
        .collect();
    let expected: Vec<_> = expected
        .iter()
        .map(|(a, b, c, d)| (a.to_string(), b.to_string(), c.to_string(), d.to_string()))
        .collect();
    assert_eq!(actual, expected, "新增 CLI 或能力变化时更新这张表");
}

/// 约定 2「不支持要说出来」：接了一部分事件的 CLI，对没接的事件必须给出原因（界面会显示）。
#[test]
fn partially_supported_events_explain_the_gaps() {
    let registry = CliToolRegistry::with_builtin_adapters();
    let mut silent = Vec::new();
    for tool in registry.list_tools() {
        let adapter = registry.get(&tool.id).unwrap();
        let (mapped, missing): (Vec<_>, Vec<_>) = events()
            .into_iter()
            .partition(|(_, event)| adapter.map_cc_pane_event(event).is_some());
        if mapped.is_empty() {
            continue;
        }
        for (name, event) in missing {
            let reason = adapter.unsupported_cc_pane_event_reason(&event);
            if reason.is_none_or(|reason| reason.trim().is_empty()) {
                silent.push(format!("{}: {name}", tool.id));
            }
        }
    }
    assert!(silent.is_empty(), "没有说明原因：{silent:?}");
}
