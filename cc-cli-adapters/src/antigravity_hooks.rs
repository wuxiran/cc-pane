//! Antigravity CLI（`agy`）的生命周期 hooks：每会话 staging 里的 `.agents/hooks.json`。
//!
//! 事实来源：agy 1.5.22 内置文档 `builtin/skills/agy-customizations/docs/hooks.md`，以及
//! **2026-12-13 实机验证**（临时目录 + 探针 hook，`-p` 与 PTY 交互各跑一次）：
//! - `hooks.json` 是「hook 名 → 事件 → 处理器」的对象；同一事件的多个命名 hook 依次执行。
//!   事件：`SessionStart` / `PreInvocation` / `PostInvocation` / `Stop`（处理器平铺）与
//!   `PreToolUse` / `PostToolUse`（`{matcher, hooks}` 分组）。没有 SessionEnd、Notification、
//!   PreCompact 对应物。
//! - stdin 是 camelCase JSON（公共字段 `conversationId`、`workspacePaths`、`cwd`、
//!   `hookEventName`…），stdout 必须是 JSON。
//! - **`--add-dir` 目录根的 `.agents/hooks.json` 会被加载，且不要求信任**：交互模式下 cwd 未被信任时，
//!   cwd 的 `.agents/hooks.json` 不触发，staging 里的照常触发（日志
//!   `hooks_manager.go] loaded N named hooks from N hooks.json file(s)`）。
//! - hook 子进程继承 agy 的环境变量（`CC_PANES_*` 实测可见），工作目录是 hooks.json 所在目录。
//!
//! 因此 cc-pane 不写用户项目的 `.agents/`、也不碰全局 `~/.gemini/config/hooks.json`：
//! - [`CliToolAdapter::sync_project_hooks`] 把按项目开关算好的 hooks 文档写进
//!   `<项目>/.ccpanes/.cache/antigravity-hooks.json`（机器本地，`.ccpanes/.gitignore` 挡住）；
//! - `build_command` 把它和会话级条目（系统提示词）合并，落到每会话 staging 的
//!   `.agents/hooks.json`，再经 `--add-dir` 交给 agy。会话外的 agy 永远看不到这些 hook。

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{anyhow, Context, Result};
use serde_json::{json, Map, Value};

use crate::{
    CcPaneEvent, CliAdapterContext, NativeHookBinding, ProjectHookDefinition, ProjectHookStatus,
    ToolKind, ToolMatcher,
};

/// 按项目物化好的 hooks 文档（`.ccpanes/.cache/` 下，机器本地）。
pub const PROJECT_HOOKS_CACHE_FILE: &str = "antigravity-hooks.json";
/// cc-pane 拥有的命名 hook 前缀（同一 hooks.json 里与用户 / 插件的命名 hook 并存）。
pub const OWNED_HOOK_PREFIX: &str = "cc-panes-";

/// 一条 cc-pane hook：开关名 → agy 原生事件 → cc-panes-cli-hook 子命令。
///
/// **不装 `PreToolUse`**：它的输出 `decision` 是必填的权限决定，1.5.22 实测回 `{}` 被当成拒绝
/// （"tool call denied by pre-tool hook"），而 `allow` / `ask` 都会改变用户的审批语义
/// （`allow` 绕过审批，`ask` 在 YOLO / auto 模式下的表现未验证）。工具开始的状态由
/// OSC 7501 的 `working` 覆盖。
struct AgyHookDef {
    name: &'static str,
    label: &'static str,
    event: &'static str,
    subcommand: &'static str,
    /// `PreToolUse` / `PostToolUse` 用 `{matcher, hooks}` 分组，其余事件处理器平铺。
    grouped: bool,
    timeout_secs: u32,
}

const HOOK_DEFS: &[AgyHookDef] = &[
    AgyHookDef {
        name: "session-inject",
        label: "Session Init (resume id)",
        event: "SessionStart",
        subcommand: "session-init",
        grouped: false,
        timeout_secs: 10,
    },
    AgyHookDef {
        name: "state-prompt-before",
        label: "State: prompt before",
        event: "PreInvocation",
        subcommand: "prompt-before",
        grouped: false,
        timeout_secs: 5,
    },
    AgyHookDef {
        name: "state-tool-after",
        label: "State: tool after",
        event: "PostToolUse",
        subcommand: "tool-after",
        grouped: true,
        timeout_secs: 5,
    },
    AgyHookDef {
        name: "state-turn-end",
        label: "State: turn end / error",
        event: "Stop",
        subcommand: "turn-end",
        grouped: false,
        timeout_secs: 5,
    },
];

fn owned_key(def: &AgyHookDef) -> String {
    format!("{OWNED_HOOK_PREFIX}{}", def.name)
}

/// `<项目>/.ccpanes/.cache/antigravity-hooks.json`
pub fn project_hooks_cache_path(project_path: &Path) -> PathBuf {
    project_path
        .join(".ccpanes")
        .join(".cache")
        .join(PROJECT_HOOKS_CACHE_FILE)
}

/// 带存在性守卫的 hook 命令。agy 要求 stdout 是 JSON，二进制不在时回一个 `{}`。
/// Windows 形态（`cmd /c`）未实机验证。
fn hook_command(binary_path: &Path, subcommand: &str) -> String {
    let path = binary_path.to_string_lossy();
    if cfg!(windows) {
        format!(r#"if exist "{path}" ("{path}" {subcommand}) else (echo {{}})"#)
    } else {
        let quoted = format!("'{}'", path.replace('\'', "'\\''"));
        format!("if [ -x {quoted} ]; then {quoted} {subcommand}; else echo '{{}}'; fi")
    }
}

fn handler(command: String, timeout_secs: u32) -> Value {
    json!({ "type": "command", "command": command, "timeout": timeout_secs })
}

/// 一个命名 hook 的事件体。
fn named_hook(event: &str, grouped: bool, handler: Value) -> Value {
    let handlers = if grouped {
        json!([{ "matcher": "*", "hooks": [handler] }])
    } else {
        json!([handler])
    };
    let mut body = Map::new();
    body.insert(event.to_string(), handlers);
    Value::Object(body)
}

/// 按开关生成项目 hooks 文档（只含 cc-pane 自己的命名 hook）。
fn build_project_document(
    binary_path: &Path,
    desired: &HashMap<String, bool>,
) -> Map<String, Value> {
    let mut doc = Map::new();
    for def in HOOK_DEFS {
        if desired.get(def.name).copied().unwrap_or(true) {
            let handler = handler(hook_command(binary_path, def.subcommand), def.timeout_secs);
            doc.insert(owned_key(def), named_hook(def.event, def.grouped, handler));
        }
    }
    doc
}

fn read_document(path: &Path) -> Result<Option<Map<String, Value>>> {
    let raw = match fs::read_to_string(path) {
        Ok(raw) => raw,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error).with_context(|| format!("read {}", path.display())),
    };
    match serde_json::from_str::<Value>(&raw)
        .with_context(|| format!("parse {}", path.display()))?
    {
        Value::Object(map) => Ok(Some(map)),
        _ => Err(anyhow!("{} root is not an object", path.display())),
    }
}

pub(crate) fn project_hook_definitions() -> Vec<ProjectHookDefinition> {
    HOOK_DEFS
        .iter()
        .map(|def| ProjectHookDefinition {
            name: def.name.to_string(),
            label: def.label.to_string(),
        })
        .collect()
}

pub(crate) fn project_hook_statuses(project_path: &Path) -> Result<Vec<ProjectHookStatus>> {
    let doc = read_document(&project_hooks_cache_path(project_path))?.unwrap_or_default();
    Ok(HOOK_DEFS
        .iter()
        .map(|def| ProjectHookStatus {
            name: def.name.to_string(),
            label: def.label.to_string(),
            enabled: doc.contains_key(&owned_key(def)),
            supported: true,
            reason: None,
        })
        .collect())
}

pub(crate) fn sync_project_hooks(
    project_path: &Path,
    hook_binary_path: Option<&Path>,
    desired: &HashMap<String, bool>,
) -> Result<()> {
    let path = project_hooks_cache_path(project_path);
    let any_enabled = HOOK_DEFS
        .iter()
        .any(|def| desired.get(def.name).copied().unwrap_or(true));
    if !any_enabled {
        return remove_if_exists(&path);
    }
    let binary = hook_binary_path.ok_or_else(|| anyhow!("cc-panes-cli-hook binary not found"))?;
    let doc = build_project_document(binary, desired);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).with_context(|| format!("create {}", parent.display()))?;
    }
    crate::mcp_file_injection::ensure_ccpanes_gitignore(project_path);
    crate::fs_atomic::write_atomic(&path, serde_json::to_string_pretty(&Value::Object(doc))?)
        .with_context(|| format!("write {}", path.display()))?;
    Ok(())
}

pub(crate) fn cleanup_project_hooks(project_path: &Path) -> Result<Vec<PathBuf>> {
    let path = project_hooks_cache_path(project_path);
    if !path.exists() {
        return Ok(Vec::new());
    }
    remove_if_exists(&path)?;
    Ok(vec![path])
}

fn remove_if_exists(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error).with_context(|| format!("remove {}", path.display())),
    }
}

/// 本次会话要落到 staging `.agents/hooks.json` 的文档：启动目录（其次项目目录）下物化好的
/// 项目 hooks。没有任何条目时返回 None。
pub(crate) fn session_document(ctx: &CliAdapterContext) -> Option<Map<String, Value>> {
    let mut candidates = vec![PathBuf::from(ctx.launch_dir())];
    let project = PathBuf::from(ctx.project_path.trim());
    if !candidates.contains(&project) {
        candidates.push(project);
    }
    candidates.into_iter().find_map(|dir| {
        match read_document(&project_hooks_cache_path(&dir)) {
            Ok(Some(doc)) => {
                // 只搬 cc-pane 自己的命名 hook：缓存文件是我们写的，但不信任被手改出的别的东西。
                let owned: Map<String, Value> = doc
                    .into_iter()
                    .filter(|(key, _)| key.starts_with(OWNED_HOOK_PREFIX))
                    .collect();
                (!owned.is_empty()).then_some(owned)
            }
            Ok(None) => None,
            Err(error) => {
                tracing::warn!(%error, "antigravity: ignoring unreadable project hooks cache");
                None
            }
        }
    })
}

/// 会话系统提示词的命名 hook（不依赖项目开关，也不依赖 cc-panes-cli-hook）。
pub const SYSTEM_PROMPT_HOOK: &str = "cc-panes-system-prompt";

/// 系统提示词：agy 没有 `--append-system-prompt` 类 flag，改由 SessionStart hook 输出
/// `{"injectSteps":[{"systemMessage":{"systemMessage":"..."}}]}`（agy hooks 文档的 SessionStart
/// 契约）。2026-12-13 实测：`-p` 与交互会话里模型都照做了注入的指令，续接会话里仍保留
/// （systemMessage 留在会话轨迹里，续接时 SessionStart 不再触发也无妨）。
///
/// 输出 JSON 预先写进 staging 的 `.ccpanes/system-prompt.json`，hook 只是 `cat` / `type` 它，
/// 返回要并进 hooks 文档的（名字, 事件体）。
pub(crate) fn stage_system_prompt(staging: &Path, prompt: &str) -> Result<(String, Value)> {
    let dir = staging.join(".ccpanes");
    fs::create_dir_all(&dir).with_context(|| format!("create {}", dir.display()))?;
    let path = dir.join("system-prompt.json");
    let output = json!({
        "injectSteps": [{ "systemMessage": { "systemMessage": prompt } }]
    });
    fs::write(&path, serde_json::to_string(&output)?)
        .with_context(|| format!("write {}", path.display()))?;
    let path = path.to_string_lossy();
    let command = if cfg!(windows) {
        format!(r#"type "{path}""#)
    } else {
        format!("cat '{}'", path.replace('\'', "'\\''"))
    };
    Ok((
        SYSTEM_PROMPT_HOOK.to_string(),
        named_hook("SessionStart", false, handler(command, 5)),
    ))
}

/// 把文档写进 staging 的 `.agents/hooks.json`。
pub(crate) fn write_session_hooks(staging: &Path, doc: &Map<String, Value>) -> Result<PathBuf> {
    let dir = staging.join(".agents");
    fs::create_dir_all(&dir).with_context(|| format!("create {}", dir.display()))?;
    let path = dir.join("hooks.json");
    fs::write(
        &path,
        serde_json::to_string_pretty(&Value::Object(doc.clone()))?,
    )
    .with_context(|| format!("write {}", path.display()))?;
    Ok(path)
}

pub(crate) fn map_cc_pane_event(event: &CcPaneEvent) -> Option<NativeHookBinding> {
    match event {
        CcPaneEvent::SessionInit => Some(NativeHookBinding::new("SessionStart", None, 10)),
        CcPaneEvent::PromptBefore => Some(NativeHookBinding::new("PreInvocation", None, 5)),
        CcPaneEvent::ToolAfter(matcher) => Some(NativeHookBinding::new(
            "PostToolUse",
            Some(&render_tool_matcher(matcher)),
            5,
        )),
        // Stop 一条 hook 同时承担两者：cli-hook 按 `terminationReason == "ERROR"` 改报 error。
        CcPaneEvent::TurnEnd | CcPaneEvent::Error => Some(NativeHookBinding::new("Stop", None, 5)),
        CcPaneEvent::ToolBefore(_)
        | CcPaneEvent::SessionResume
        | CcPaneEvent::SessionEnd
        | CcPaneEvent::BeforeCompact
        | CcPaneEvent::WaitingInput => None,
    }
}

pub(crate) fn unsupported_cc_pane_event_reason(event: &CcPaneEvent) -> Option<&'static str> {
    match event {
        CcPaneEvent::ToolBefore(_) => Some(
            "agy PreToolUse must return a permission decision; CC-Panes leaves approvals untouched",
        ),
        CcPaneEvent::SessionResume => {
            Some("agy SessionStart does not distinguish resumed conversations")
        }
        CcPaneEvent::SessionEnd => {
            Some("agy has no SessionEnd hook; the PTY exit ends the session")
        }
        CcPaneEvent::BeforeCompact => Some("agy has no compaction hook"),
        CcPaneEvent::WaitingInput => Some(
            "agy has no notification hook; waiting-input comes from its OSC 7501 terminal status",
        ),
        _ => None,
    }
}

/// agy matcher 是对工具名的正则（`run_command`、`view_file`…，由 step type 小写化而来）。
/// 只有「全部」与终端命令能确定映射；其余退回全部，细粒度判断留给 hook 子命令。
pub(crate) fn render_tool_matcher(matcher: &ToolMatcher) -> String {
    match matcher.tool {
        ToolKind::Bash => "run_command".to_string(),
        _ => "*".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all_enabled() -> HashMap<String, bool> {
        HashMap::new()
    }

    #[test]
    fn sync_writes_owned_named_hooks_in_agy_shape() {
        let dir = tempfile::tempdir().unwrap();
        let binary = Path::new("/opt/CC Panes/cc-panes-cli-hook");

        sync_project_hooks(dir.path(), Some(binary), &all_enabled()).unwrap();

        let doc = read_document(&project_hooks_cache_path(dir.path()))
            .unwrap()
            .unwrap();
        assert_eq!(doc.len(), HOOK_DEFS.len());
        assert!(doc.keys().all(|key| key.starts_with(OWNED_HOOK_PREFIX)));

        // 平铺事件：处理器数组直接挂在事件下
        let session = &doc["cc-panes-session-inject"]["SessionStart"][0];
        assert_eq!(session["type"], "command");
        assert_eq!(session["timeout"], 10);
        let command = session["command"].as_str().unwrap();
        if !cfg!(windows) {
            assert_eq!(
                command,
                "if [ -x '/opt/CC Panes/cc-panes-cli-hook' ]; then '/opt/CC Panes/cc-panes-cli-hook' session-init; else echo '{}'; fi"
            );
        }
        assert!(
            doc["cc-panes-state-prompt-before"]["PreInvocation"][0]["command"]
                .as_str()
                .unwrap()
                .contains(" prompt-before")
        );
        assert!(doc["cc-panes-state-turn-end"]["Stop"][0]["command"]
            .as_str()
            .unwrap()
            .contains(" turn-end"));

        // 工具事件：{matcher, hooks} 分组
        let tool = &doc["cc-panes-state-tool-after"]["PostToolUse"][0];
        assert_eq!(tool["matcher"], "*");
        assert!(tool["hooks"][0]["command"]
            .as_str()
            .unwrap()
            .contains(" tool-after"));
        // PreToolUse 的 `{}` 会被 agy 当成拒绝，绝不能装
        assert!(doc.values().all(|hook| hook.get("PreToolUse").is_none()));

        // .ccpanes/.gitignore 守卫挡住缓存目录
        assert!(dir.path().join(".ccpanes/.gitignore").is_file());
    }

    #[test]
    fn statuses_follow_the_cache_document_and_toggles() {
        let dir = tempfile::tempdir().unwrap();
        let statuses = project_hook_statuses(dir.path()).unwrap();
        assert_eq!(statuses.len(), HOOK_DEFS.len());
        assert!(statuses.iter().all(|s| s.supported && !s.enabled));

        let desired = HashMap::from([("state-tool-after".to_string(), false)]);
        sync_project_hooks(dir.path(), Some(Path::new("/bin/hook")), &desired).unwrap();
        let statuses = project_hook_statuses(dir.path()).unwrap();
        for status in statuses {
            assert_eq!(status.enabled, status.name != "state-tool-after");
        }
    }

    #[test]
    fn all_disabled_removes_the_cache_and_needs_no_binary() {
        let dir = tempfile::tempdir().unwrap();
        sync_project_hooks(dir.path(), Some(Path::new("/bin/hook")), &all_enabled()).unwrap();
        let desired: HashMap<String, bool> = HOOK_DEFS
            .iter()
            .map(|def| (def.name.to_string(), false))
            .collect();

        sync_project_hooks(dir.path(), None, &desired).unwrap();

        assert!(!project_hooks_cache_path(dir.path()).exists());
        assert!(sync_project_hooks(dir.path(), None, &all_enabled()).is_err());
    }

    #[test]
    fn cleanup_removes_only_our_cache_file() {
        let dir = tempfile::tempdir().unwrap();
        let user_hooks = dir.path().join(".agents/hooks.json");
        fs::create_dir_all(user_hooks.parent().unwrap()).unwrap();
        fs::write(&user_hooks, r#"{"mine":{"Stop":[]}}"#).unwrap();
        sync_project_hooks(dir.path(), Some(Path::new("/bin/hook")), &all_enabled()).unwrap();

        let removed = cleanup_project_hooks(dir.path()).unwrap();

        assert_eq!(removed, vec![project_hooks_cache_path(dir.path())]);
        assert!(user_hooks.is_file());
        assert!(cleanup_project_hooks(dir.path()).unwrap().is_empty());
    }

    #[test]
    fn session_document_keeps_only_owned_entries() {
        let dir = tempfile::tempdir().unwrap();
        let cache = project_hooks_cache_path(dir.path());
        fs::create_dir_all(cache.parent().unwrap()).unwrap();
        fs::write(
            &cache,
            r#"{"cc-panes-state-turn-end":{"Stop":[]},"someone-else":{"Stop":[]}}"#,
        )
        .unwrap();
        let ctx = CliAdapterContext {
            project_path: dir.path().to_string_lossy().into_owned(),
            ..crate::antigravity::tests::context()
        };

        let doc = session_document(&ctx).unwrap();

        assert_eq!(
            doc.keys().cloned().collect::<Vec<_>>(),
            vec!["cc-panes-state-turn-end".to_string()]
        );
    }

    #[test]
    fn system_prompt_is_a_cat_of_the_prebuilt_session_start_output() {
        let staging = tempfile::tempdir().unwrap();
        let prompt = "Follow the spec.\nQuote: \"it's\"";

        let (name, body) = stage_system_prompt(staging.path(), prompt).unwrap();

        assert_eq!(name, SYSTEM_PROMPT_HOOK);
        let file = staging.path().join(".ccpanes/system-prompt.json");
        let output: Value = serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!(
            output,
            json!({"injectSteps": [{"systemMessage": {"systemMessage": prompt}}]})
        );
        let command = body["SessionStart"][0]["command"].as_str().unwrap();
        if !cfg!(windows) {
            assert_eq!(command, format!("cat '{}'", file.display()));
            // 真的跑一遍：sh -c 输出的就是 agy 要的 JSON
            let out = std::process::Command::new("sh")
                .arg("-c")
                .arg(command)
                .output()
                .unwrap();
            let echoed: Value = serde_json::from_slice(&out.stdout).unwrap();
            assert_eq!(echoed, output);
        }
    }

    #[test]
    fn event_mapping_matches_agy_hook_surface() {
        let any = ToolMatcher::any();
        let cases = [
            (CcPaneEvent::SessionInit, Some("SessionStart")),
            (CcPaneEvent::PromptBefore, Some("PreInvocation")),
            (CcPaneEvent::ToolBefore(any.clone()), None),
            (CcPaneEvent::ToolAfter(any.clone()), Some("PostToolUse")),
            (CcPaneEvent::TurnEnd, Some("Stop")),
            (CcPaneEvent::Error, Some("Stop")),
            (CcPaneEvent::SessionResume, None),
            (CcPaneEvent::SessionEnd, None),
            (CcPaneEvent::BeforeCompact, None),
            (CcPaneEvent::WaitingInput, None),
        ];
        for (event, expected) in cases {
            let binding = map_cc_pane_event(&event);
            assert_eq!(binding.as_ref().map(|b| b.event.as_str()), expected);
            assert_eq!(
                unsupported_cc_pane_event_reason(&event).is_some(),
                expected.is_none(),
                "{event:?}"
            );
        }
        let bash = ToolMatcher {
            tool: ToolKind::Bash,
            ..ToolMatcher::any()
        };
        assert_eq!(render_tool_matcher(&bash), "run_command");
        assert_eq!(render_tool_matcher(&any), "*");
    }
}
