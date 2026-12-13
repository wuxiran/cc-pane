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
use std::path::{Path, PathBuf};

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

/// adapter 下发的显式启动目录（只在启动请求带了 cwd 时有），见 cc-cli-adapters
/// `antigravity::LAUNCH_CWD_ENV`。
const LAUNCH_CWD_ENV: &str = cc_cli_adapters::ANTIGRAVITY_LAUNCH_CWD_ENV;

/// 本会话的 staging 目录：`<数据目录>/skill-staging/<PTY 会话 id>`（与 adapter 的
/// `skill_mounts::session_staging_dir` 同一个函数）。数据目录按 hook 的统一口径解析
/// （`CC_PANES_DATA_DIR` 优先）。
fn session_staging_dir(env: &dyn Fn(&str) -> Option<String>) -> Option<PathBuf> {
    let session = env("CC_PANES_PTY_SESSION_ID")?;
    let data_dir = match env("CC_PANES_DATA_DIR").filter(|dir| !dir.trim().is_empty()) {
        Some(dir) => PathBuf::from(dir),
        None => cc_panes_paths::DataDirResolver::from_env().data_dir(),
    };
    cc_cli_adapters::skill_mounts::session_staging_dir(&data_dir, session.trim())
}

/// `path` 是不是本会话 staging（或其中的子目录）。比较规范化前后两种形态（macOS 的
/// `/var` → `/private/var` 之类）。
fn is_session_staging(path: &Path, staging: &Path) -> bool {
    if path.starts_with(staging) {
        return true;
    }
    match (dunce::canonicalize(path), dunce::canonicalize(staging)) {
        (Ok(path), Ok(staging)) => path.starts_with(staging),
        _ => false,
    }
}

/// 回报给 launch history 的启动目录（resume 时 PTY 在这里重开）。
///
/// agy 的 `cwd` 一般是启动目录，但启动目录未被信任时工作区只剩 `--add-dir` 的 staging
/// （1.5.22 实测 `cwd` / `workspacePaths` 都只有 staging），把它记成启动目录会让 resume
/// 落进一个会被回收的临时目录。只按「数据目录 + 本会话 id」认 staging（用户自己叫
/// `skill-staging` 的目录不受影响）；输入里没有别的路径时依次退回显式启动目录、工作空间、项目。
fn resume_cwd(payload: &Value, env: &dyn Fn(&str) -> Option<String>) -> Option<String> {
    let staging = session_staging_dir(env);
    let workspace_paths = payload
        .get("workspacePaths")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str);
    let from_payload = payload
        .get("cwd")
        .and_then(Value::as_str)
        .into_iter()
        .chain(workspace_paths)
        .map(str::trim)
        .find(|path| {
            !path.is_empty()
                && !staging
                    .as_deref()
                    .is_some_and(|staging| is_session_staging(Path::new(path), staging))
        })
        .map(str::to_string);
    from_payload.or_else(|| {
        [
            LAUNCH_CWD_ENV,
            "CC_PANES_WORKSPACE_PATH",
            "CC_PANES_PROJECT_PATH",
        ]
        .into_iter()
        .find_map(|key| env(key).filter(|value| !value.trim().is_empty()))
    })
}

fn report_conversation_id(payload: &Value) {
    let Some(id) = conversation_id(payload) else {
        eprintln!("[ccpanes-hook] antigravity: conversationId missing in SessionStart payload");
        return;
    };
    let cwd = resume_cwd(payload, &optional_env).unwrap_or_default();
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

    fn env_of(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let map: std::collections::HashMap<String, String> = pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        move |key| map.get(key).cloned()
    }

    #[test]
    fn launch_cwd_skips_the_per_session_staging_dir() {
        let env = env_of(&[
            ("CC_PANES_DATA_DIR", "/data"),
            ("CC_PANES_PTY_SESSION_ID", "s1"),
            ("CC_PANES_PROJECT_PATH", "/work/proj"),
        ]);
        let trusted = json!({
            "cwd": "/work/proj",
            "workspacePaths": ["/work/proj", "/data/skill-staging/s1"]
        });
        assert_eq!(resume_cwd(&trusted, &env).as_deref(), Some("/work/proj"));

        let workspace = json!({
            "cwd": "/data/skill-staging/s1",
            "workspacePaths": ["/data/skill-staging/s1", "/work/ws"]
        });
        assert_eq!(resume_cwd(&workspace, &env).as_deref(), Some("/work/ws"));
    }

    /// 审阅 #7：只按「数据目录 + 本会话 id」认 staging；用户自己叫 skill-staging 的目录照常用。
    #[test]
    fn staging_is_identified_by_full_root_and_session_id() {
        let env = env_of(&[
            ("CC_PANES_DATA_DIR", "/data"),
            ("CC_PANES_PTY_SESSION_ID", "s1"),
        ]);
        let users_dir = json!({ "cwd": "/home/me/skill-staging/notes" });
        assert_eq!(
            resume_cwd(&users_dir, &env).as_deref(),
            Some("/home/me/skill-staging/notes")
        );
        // 别的会话的 staging 也不是本会话的，但它不可能出现在本会话的输入里；这里只验证
        // 判定只认本会话
        let other_session = json!({ "cwd": "/data/skill-staging/s2" });
        assert_eq!(
            resume_cwd(&other_session, &env).as_deref(),
            Some("/data/skill-staging/s2")
        );
        let nested = json!({ "cwd": "/data/skill-staging/s1/.agents" });
        assert_eq!(resume_cwd(&nested, &env), None);
    }

    /// 输入里只有 staging（启动目录未被信任）：显式启动目录 → 工作空间 → 项目。
    #[test]
    fn staging_only_payload_falls_back_to_launch_cwd_then_workspace_then_project() {
        let untrusted = json!({
            "cwd": "/data/skill-staging/s1",
            "workspacePaths": ["/data/skill-staging/s1"]
        });
        let base = [
            ("CC_PANES_DATA_DIR", "/data"),
            ("CC_PANES_PTY_SESSION_ID", "s1"),
            ("CC_PANES_PROJECT_PATH", "/work/ws/app"),
        ];
        let mut all = base.to_vec();
        all.push(("CC_PANES_WORKSPACE_PATH", "/work/ws"));
        all.push((LAUNCH_CWD_ENV, "/work/ws/app/sub"));
        assert_eq!(
            resume_cwd(&untrusted, &env_of(&all)).as_deref(),
            Some("/work/ws/app/sub")
        );
        all.pop();
        assert_eq!(
            resume_cwd(&untrusted, &env_of(&all)).as_deref(),
            Some("/work/ws")
        );
        assert_eq!(
            resume_cwd(&untrusted, &env_of(&base)).as_deref(),
            Some("/work/ws/app")
        );
    }

    #[test]
    fn every_event_answers_with_an_empty_json_object() {
        for event in ["session-init", "prompt-before", "tool-after", "turn-end"] {
            let out: Value = serde_json::from_str(response_for(event)).unwrap();
            assert_eq!(out, json!({}), "{event}");
        }
    }
}
