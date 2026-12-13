//! Antigravity CLI（`agy`）hooks.json 模式。
//!
//! `CC_PANES_CLI_TOOL=antigravity` 时，cc-pane 事件子命令改走这里（main.rs 一处分发）：
//! - stdin 是 agy 的 camelCase JSON（`conversationId`、`cwd`、`hookEventName`、
//!   Stop 的 `terminationReason`…，见 agy 内置 `agy-customizations/docs/hooks.md`）；
//! - **stdout 必须是一个 JSON 对象**（agy 的 hook 协议），所以不打 Claude 的纯文本上下文、
//!   也不发 `terminalSequence`——agy 自己用 OSC 7501 报终端状态，后端直接解析。
//!
//! 事件：
//! - `session-init`（SessionStart）：上报状态机 + 把 `conversationId` 作为 resume id 经
//!   `/api/terminal/session-started` 回报（来源 hook，优先级 35），`cliTool` 固定 `antigravity`；
//! - `turn-end`（Stop）：`terminationReason == "ERROR"` 改报 `error`；
//! - 其余（prompt-before / tool-after）原样上报。
//!
//! 输出一律 `{}`（不注入任何步骤）。adapter 不装 `PreToolUse`：那里的 `{}` 会被 agy 当成拒绝。

use std::io::Read;

use serde_json::Value;

use crate::common::env::{detect_runtime_kind, optional_env};

/// 写进 `CC_PANES_CLI_TOOL` 的 CLI id（与 cc-cli-adapters 的 adapter id 一致）。
pub const CLI_TOOL: &str = "antigravity";

/// 当前 hook 是否由 agy 触发。
pub fn is_active() -> bool {
    optional_env("CC_PANES_CLI_TOOL").as_deref() == Some(CLI_TOOL)
}

/// agy 模式入口：`event_name` 是 cc-pane 事件子命令名。
pub fn run(event_name: &str) {
    let mut raw = String::new();
    let _ = std::io::stdin().read_to_string(&mut raw);
    let payload: Value = serde_json::from_str(&raw).unwrap_or(Value::Null);

    let reported = reported_event(event_name, &payload);
    crate::events::dispatch::report_with_payload(reported, &raw);

    if event_name == "session-init" {
        report_conversation_id(&payload);
    }

    println!("{}", response_for(event_name));
}

/// Stop 一条 hook 同时承担 turn-end 与 error。
fn reported_event<'a>(event_name: &'a str, payload: &Value) -> &'a str {
    if event_name == "turn-end"
        && payload.get("terminationReason").and_then(Value::as_str) == Some("ERROR")
    {
        "error"
    } else {
        event_name
    }
}

/// agy 要求 stdout 是 JSON 对象；空对象 = 不改任何行为。
fn response_for(_event_name: &str) -> &'static str {
    "{}"
}

fn conversation_id(payload: &Value) -> Option<&str> {
    payload
        .get("conversationId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|id| !id.is_empty())
}

/// 回报给 launch history 的启动目录（resume 时 PTY 在这里重开）。
///
/// agy 的 `cwd` 一般是项目目录，但启动目录未被信任时工作区只剩 `--add-dir` 的 staging
/// （1.5.22 实测 `cwd` / `workspacePaths` 都只有 staging），把它记成启动目录会让 resume
/// 落进一个会被回收的临时目录。排除 staging 后再取，取不到退回会话环境里的路径。
fn launch_cwd(payload: &Value) -> Option<String> {
    let is_staging = |path: &str| {
        std::path::Path::new(path)
            .components()
            .any(|part| part.as_os_str() == "skill-staging")
    };
    let workspace_paths = payload
        .get("workspacePaths")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str);
    payload
        .get("cwd")
        .and_then(Value::as_str)
        .into_iter()
        .chain(workspace_paths)
        .map(str::trim)
        .find(|path| !path.is_empty() && !is_staging(path))
        .map(str::to_string)
}

fn report_conversation_id(payload: &Value) {
    let Some(id) = conversation_id(payload) else {
        eprintln!("[ccpanes-hook] antigravity: conversationId missing in SessionStart payload");
        return;
    };
    let cwd = launch_cwd(payload)
        .or_else(|| optional_env("CC_PANES_WORKSPACE_PATH"))
        .or_else(|| optional_env("CC_PANES_PROJECT_PATH"))
        .unwrap_or_default();
    if let Err(error) =
        crate::session_start::send_session_started(id, CLI_TOOL, detect_runtime_kind(), cwd)
    {
        eprintln!("[ccpanes-hook] antigravity: session-started API failed: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn stop_with_error_reason_reports_error() {
        let error = json!({"hookEventName": "Stop", "terminationReason": "ERROR", "error": "boom"});
        assert_eq!(reported_event("turn-end", &error), "error");

        for reason in ["NO_TOOL_CALL", "USER_CANCELED", "MAX_INVOCATIONS"] {
            let payload = json!({"terminationReason": reason});
            assert_eq!(reported_event("turn-end", &payload), "turn-end");
        }
        assert_eq!(reported_event("turn-end", &Value::Null), "turn-end");
        // 只有 Stop 会改名
        assert_eq!(
            reported_event("tool-after", &json!({"terminationReason": "ERROR"})),
            "tool-after"
        );
    }

    /// agy 1.5.22 实测的 SessionStart 输入（字段名 camelCase）。
    #[test]
    fn conversation_id_comes_from_camel_case_session_start_payload() {
        let payload = json!({
            "conversationId": "c9b712f8-a789-4c25-8062-897aa09eedc4",
            "cwd": "/tmp/proj",
            "hookEventName": "SessionStart",
            "modelName": "gemini-4-carbon-medium",
            "rootConversationId": "c9b712f8-a789-4c25-8062-897aa09eedc4",
            "workspacePaths": ["/tmp/proj", "/tmp/staging"]
        });
        assert_eq!(
            conversation_id(&payload),
            Some("c9b712f8-a789-4c25-8062-897aa09eedc4")
        );
        assert_eq!(
            conversation_id(&json!({"session_id": "claude-style"})),
            None
        );
        assert_eq!(conversation_id(&json!({"conversationId": "  "})), None);
    }

    #[test]
    fn launch_cwd_skips_the_per_session_staging_dir() {
        let trusted = json!({
            "cwd": "/work/proj",
            "workspacePaths": ["/work/proj", "/data/skill-staging/s1"]
        });
        assert_eq!(launch_cwd(&trusted).as_deref(), Some("/work/proj"));

        // 实测：启动目录未被信任时 cwd / workspacePaths 只剩 staging
        let untrusted = json!({
            "cwd": "/data/skill-staging/s1",
            "workspacePaths": ["/data/skill-staging/s1"]
        });
        assert_eq!(launch_cwd(&untrusted), None);

        let workspace = json!({
            "cwd": "/data/skill-staging/s1",
            "workspacePaths": ["/data/skill-staging/s1", "/work/ws"]
        });
        assert_eq!(launch_cwd(&workspace).as_deref(), Some("/work/ws"));
    }

    #[test]
    fn every_event_answers_with_an_empty_json_object() {
        for event in ["session-init", "prompt-before", "tool-after", "turn-end"] {
            let out: Value = serde_json::from_str(response_for(event)).unwrap();
            assert_eq!(out, json!({}), "{event}");
        }
    }
}
