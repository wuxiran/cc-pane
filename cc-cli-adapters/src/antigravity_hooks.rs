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
//! - [`CliToolAdapter::sync_project_hooks`] 把开关（只存开关，全关也写一条显式记录）写进
//!   `<目录>/.ccpanes/.cache/antigravity-hooks.json`（机器本地，`.ccpanes/.gitignore` 挡住）；
//! - `build_command` 只读**启动目录**的那份（启动前的同步就写在这里），按本次安装的
//!   cli-hook 路径现生成命令，和会话级条目（系统提示词）合并，落到每会话 staging 的
//!   `.agents/hooks.json`，再经 `--add-dir` 交给 agy。会话外的 agy 永远看不到这些 hook。
//!   启动前同步失败 / 被跳过时不装项目 hooks（缓存可能是旧的）。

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
fn hook_command(binary_path: &Path, subcommand: &str) -> String {
    if cfg!(windows) {
        windows_hook_command(binary_path, subcommand)
    } else {
        unix_hook_command(binary_path, subcommand)
    }
}

/// POSIX `sh -c` 形态：单引号包路径（内部单引号写成 `'\''`），空格 / 括号 / `$` / Unicode
/// 都不展开。`-x` 不成立时输出 `{}`。
fn unix_hook_command(binary_path: &Path, subcommand: &str) -> String {
    let quoted = cc_panes_paths::posix_quote(&binary_path.to_string_lossy());
    format!("if [ -x {quoted} ]; then {quoted} {subcommand}; else echo '{{}}'; fi")
}

/// Windows `cmd /c` 形态（**未在 Windows 主机上实机验证**，docs/122）：
/// `if exist "<路径>" ("<路径>" <子命令>) else (echo {})`。
/// - 路径全程在双引号里：空格、`(` `)`、`&` `|` `<` `>` `^`、Unicode 都按字面处理
///   （括号块里被引号包住的 `)` 不会提前闭合块）；
/// - `%` 在双引号里也会被 cmd 当变量展开：拆成 `"..."^%"..."`，脱字符在引号外转义它；
/// - Windows 路径不可能含 `"`，不做处理。
/// - 二进制不在时 `echo {}` 输出 `{}`（cmd 的 echo 原样输出花括号）。
fn windows_hook_command(binary_path: &Path, subcommand: &str) -> String {
    let quoted = cmd_quote(&binary_path.to_string_lossy());
    format!("if exist {quoted} ({quoted} {subcommand}) else (echo {{}})")
}

fn cmd_quote(value: &str) -> String {
    format!("\"{}\"", value.replace('%', "\"^%\""))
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

/// 按开关生成项目 hooks 文档（只含 cc-pane 自己的命名 hook）。命令在**构建会话时**按当前安装的
/// cli-hook 路径现生成，缓存里只存开关（升级 / 换安装位置后不会指向旧二进制）。
fn build_project_document(
    binary_path: &Path,
    toggles: &HashMap<String, bool>,
) -> Map<String, Value> {
    let mut doc = Map::new();
    for def in HOOK_DEFS {
        if toggles.get(def.name).copied().unwrap_or(false) {
            let handler = handler(hook_command(binary_path, def.subcommand), def.timeout_secs);
            doc.insert(owned_key(def), named_hook(def.event, def.grouped, handler));
        }
    }
    doc
}

/// 缓存文件的格式标记。v1（本分支早期）存的是整份 hooks 文档，读到时按「键在即开」兼容。
const CACHE_SCHEMA: &str = "cc-panes-antigravity-hooks/v2";

/// 缓存文件里的开关：完整列出每个 hook 的开 / 关。全关也写一份（显式「全关」，与「从没配置过」
/// 区分开），不再删文件。
fn toggles_document(desired: &HashMap<String, bool>) -> Value {
    let hooks: Map<String, Value> = HOOK_DEFS
        .iter()
        .map(|def| {
            let enabled = desired.get(def.name).copied().unwrap_or(true);
            (def.name.to_string(), Value::Bool(enabled))
        })
        .collect();
    json!({ "schema": CACHE_SCHEMA, "hooks": hooks })
}

/// 解析缓存：`None` = 没有缓存（这个目录从没配置过）。
fn read_toggles(path: &Path) -> Result<Option<HashMap<String, bool>>> {
    let Some(doc) = read_document(path)? else {
        return Ok(None);
    };
    if doc.get("schema").and_then(Value::as_str) == Some(CACHE_SCHEMA) {
        let hooks = doc
            .get("hooks")
            .and_then(Value::as_object)
            .ok_or_else(|| anyhow!("{} has no hooks object", path.display()))?;
        return Ok(Some(
            HOOK_DEFS
                .iter()
                .map(|def| {
                    let enabled = hooks.get(def.name).and_then(Value::as_bool) == Some(true);
                    (def.name.to_string(), enabled)
                })
                .collect(),
        ));
    }
    // v1：整份 hooks 文档，`cc-panes-<name>` 键在即开
    Ok(Some(
        HOOK_DEFS
            .iter()
            .map(|def| (def.name.to_string(), doc.contains_key(&owned_key(def))))
            .collect(),
    ))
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
    let toggles = read_toggles(&project_hooks_cache_path(project_path))?.unwrap_or_default();
    Ok(HOOK_DEFS
        .iter()
        .map(|def| ProjectHookStatus {
            name: def.name.to_string(),
            label: def.label.to_string(),
            enabled: toggles.get(def.name).copied().unwrap_or(false),
            supported: true,
            reason: None,
        })
        .collect())
}

/// 把开关写进 `<目录>/.ccpanes/.cache/antigravity-hooks.json`。只存开关，不需要 cli-hook 路径
/// （命令在构建会话时现生成），全关也写一份显式记录。
pub(crate) fn sync_project_hooks(
    project_path: &Path,
    _hook_binary_path: Option<&Path>,
    desired: &HashMap<String, bool>,
) -> Result<()> {
    let path = project_hooks_cache_path(project_path);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).with_context(|| format!("create {}", parent.display()))?;
    }
    crate::mcp_file_injection::ensure_ccpanes_gitignore(project_path);
    crate::fs_atomic::write_atomic(
        &path,
        serde_json::to_string_pretty(&toggles_document(desired))?,
    )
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

/// 本次会话要落到 staging `.agents/hooks.json` 的项目 hooks。没有任何条目时返回 None。
///
/// 配置来源只有一个：**启动目录**（启动前的同步就写在这里，见 terminal_service 的
/// `sync_local_project_hooks_with_timeout`），不再退回项目目录——否则「工作空间显式全关」会
/// 掉到项目的旧缓存上。三种状态分开处理：
/// - 启动前同步失败 / 被启动档跳过（[`crate::PROJECT_HOOKS_SYNC_OPTION`]）→ 不装，缓存可能是旧的；
/// - 启动目录没有缓存（从没配置过）→ 不装；
/// - 有缓存 → 按开关、用本次安装的 cli-hook 路径（[`crate::HOOK_BINARY_OPTION`]）生成。
pub(crate) fn session_document(ctx: &CliAdapterContext) -> Option<Map<String, Value>> {
    let sync = ctx
        .adapter_options
        .get(crate::PROJECT_HOOKS_SYNC_OPTION)
        .and_then(Value::as_str);
    if matches!(sync, Some("failed" | "skipped")) {
        tracing::info!(
            session_id = %ctx.session_id,
            sync = sync.unwrap_or_default(),
            "antigravity: launch-time hook sync did not run cleanly, project hooks not installed"
        );
        return None;
    }
    let launch_dir = Path::new(ctx.launch_dir());
    let toggles = match read_toggles(&project_hooks_cache_path(launch_dir)) {
        Ok(Some(toggles)) => toggles,
        Ok(None) => return None,
        Err(error) => {
            tracing::warn!(%error, "antigravity: ignoring unreadable project hooks cache");
            return None;
        }
    };
    if !toggles.values().any(|enabled| *enabled) {
        return None;
    }
    let Some(binary) = ctx
        .adapter_options
        .get(crate::HOOK_BINARY_OPTION)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|path| !path.is_empty())
    else {
        tracing::warn!(
            session_id = %ctx.session_id,
            "antigravity: cc-panes-cli-hook binary unknown for this launch, project hooks not installed"
        );
        return None;
    };
    Some(build_project_document(Path::new(binary), &toggles))
}

/// 写过 hooks 缓存的目录登记（卸载时逐个清理）：`<data_dir>/antigravity-hook-caches/`，
/// 一个目录一个 `<hash>.path` 文件（内容是目录路径），并发启动互不覆盖。
///
/// 缓存写在**启动目录**里——工作空间根、显式 cwd 都可能不是已登记项目，卸载时按项目清理
/// 够不到它们，所以在构建会话时登记一次。
pub const HOOK_CACHE_LEDGER_DIR: &str = "antigravity-hook-caches";

fn ledger_entry_name(dir: &Path) -> String {
    use std::hash::{Hash, Hasher};
    // DefaultHasher::new() 的键固定，同一份二进制里同一路径得到同一个名字（只用于去重）
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    dir.hash(&mut hasher);
    format!("{:016x}.path", hasher.finish())
}

/// 登记一个写过缓存的目录（已登记则不动）。失败只 warn：少登记只影响卸载清理。
pub fn record_hook_cache_dir(data_dir: &Path, dir: &Path) {
    let ledger = data_dir.join(HOOK_CACHE_LEDGER_DIR);
    let entry = ledger.join(ledger_entry_name(dir));
    if entry.is_file() {
        return;
    }
    let result = fs::create_dir_all(&ledger)
        .and_then(|_| fs::write(&entry, dir.to_string_lossy().as_bytes()));
    if let Err(error) = result {
        tracing::warn!(dir = %dir.display(), %error, "antigravity: failed to record hooks cache dir");
    }
}

/// 卸载清理：删掉登记过的目录里的 hooks 缓存（只删我们的缓存文件），再删登记本身。
/// 返回（已删的文件，失败说明）。
pub fn cleanup_recorded_hook_caches(data_dir: &Path) -> (Vec<PathBuf>, Vec<String>) {
    let ledger = data_dir.join(HOOK_CACHE_LEDGER_DIR);
    let mut removed = Vec::new();
    let mut failed = Vec::new();
    let Ok(entries) = fs::read_dir(&ledger) else {
        return (removed, failed);
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("path") {
            continue;
        }
        let Ok(dir) = fs::read_to_string(&path) else {
            continue;
        };
        match cleanup_project_hooks(Path::new(dir.trim())) {
            Ok(paths) => removed.extend(paths),
            Err(error) => {
                failed.push(format!("{}: {error}", dir.trim()));
                continue;
            }
        }
        let _ = fs::remove_file(&path);
    }
    if failed.is_empty() {
        let _ = fs::remove_dir_all(&ledger);
    }
    (removed, failed)
}

/// 注入提示词的前言（与 CC-Panes 给其他 CLI 的会话提示词一样用英文）。
pub const SYSTEM_PROMPT_PREFACE: &str = "The following is working context and project \
conventions the user configured in CC-Panes for the current project. Follow them where they \
apply, and keep your existing safety and approval requirements.";

fn framed_system_prompt(prompt: &str) -> String {
    format!("{SYSTEM_PROMPT_PREFACE}\n\n{prompt}")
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
///
/// 提示词前面加一段说明来源的前言（[`SYSTEM_PROMPT_PREFACE`]）：实测里模型有一次把裸的
/// 注入内容当成「prompt injection attempt」，说明是谁、为什么给它这段上下文能减少这种误判。
/// 续接的会话沿用当初注入的那份（SessionStart 不再触发），之后改的提示词对续接不生效。
pub(crate) fn stage_system_prompt(staging: &Path, prompt: &str) -> Result<(String, Value)> {
    let dir = staging.join(".ccpanes");
    fs::create_dir_all(&dir).with_context(|| format!("create {}", dir.display()))?;
    let path = dir.join("system-prompt.json");
    let output = json!({
        "injectSteps": [{ "systemMessage": { "systemMessage": framed_system_prompt(prompt) } }]
    });
    fs::write(&path, serde_json::to_string(&output)?)
        .with_context(|| format!("write {}", path.display()))?;
    let path = path.to_string_lossy();
    let command = if cfg!(windows) {
        format!("type {}", cmd_quote(&path))
    } else {
        format!("cat {}", cc_panes_paths::posix_quote(&path))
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
#[path = "antigravity_hooks_tests.rs"]
mod tests;
