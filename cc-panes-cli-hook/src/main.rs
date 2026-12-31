mod antigravity;
mod common;
mod events;
mod notify;
mod permission_request;
mod plan_archive;
mod session_start;
mod statusline;

#[cfg(test)]
mod permission_request_tests;

use clap::{Parser, Subcommand};
use std::io::Read;

#[derive(Parser)]
#[command(
    name = "cc-panes-cli-hook",
    about = "Shared CLI hook runner for CC-Panes"
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    // ============ 原有子命令（保留兼容） ============
    /// SessionStart hook - inject project and workspace context（保留：当前 adapter 写入此名）
    SessionStart,
    /// PostToolUse hook - archive plan files（保留：当前 adapter 写入此名）
    PlanArchive,
    /// Explicitly trigger a CC-Panes notification via the local orchestrator API
    Notify(notify::NotifyArgs),
    /// Claude PermissionRequest hook - ask the local queue orchestrator for a decision
    PermissionRequest,
    /// Claude statusLine command - record subscription usage, then run the user's own statusLine
    Statusline,

    // ============ cc-pane 抽象事件子命令（阶段 1：alias，阶段 2 落地业务逻辑） ============
    //
    // 子命令按 cc-pane 事件命名（与 Claude/Codex 原生事件名解耦）。
    // 阶段 1 暂时 alias 到现有实现：
    //   - session-init / session-resume → session_start::run（内部按 stdin.source 自分发，行为不变）
    //   - tool-after                    → plan_archive::run（行为不变）
    //   - 其余子命令暂返回未实现错误（阶段 2 接入 SessionStateMachine 时填充）
    /// cc-pane SessionInit hook（alias → SessionStart，业务逻辑阶段 2 接入）
    SessionInit,
    /// cc-pane SessionResume hook（alias → SessionStart，业务逻辑阶段 2 接入）
    SessionResume,
    /// cc-pane SessionEnd hook（阶段 2 实现）
    SessionEnd,
    /// cc-pane PromptBefore hook（阶段 2 实现）
    PromptBefore,
    /// cc-pane ToolBefore hook（阶段 2 实现）
    ToolBefore,
    /// cc-pane ToolAfter hook（alias → PlanArchive，业务逻辑阶段 2 接入）
    ToolAfter,
    /// cc-pane TurnEnd hook（阶段 2 实现）
    TurnEnd,
    /// cc-pane BeforeCompact hook（阶段 2 实现）
    BeforeCompact,
    /// cc-pane WaitingInput hook（阶段 2 实现）
    WaitingInput,
    /// cc-pane Error hook（阶段 2 实现）
    Error,
}

fn main() {
    let cli = Cli::parse();
    // agy 的 hooks.json 协议（camelCase stdin、JSON stdout）与 Claude 不同，整体分到自己的模块。
    if antigravity::is_active() {
        if let Some(event_name) = cli.command.cc_pane_event_name() {
            antigravity::run(event_name);
            return;
        }
    }
    match cli.command {
        // 原有子命令（adapter 当前仍写这些名字）
        Commands::SessionStart => session_start::run(),
        Commands::PlanArchive => plan_archive::run(),
        Commands::Notify(args) => notify::run(args),
        Commands::PermissionRequest => permission_request::run(),
        Commands::Statusline => statusline::run(),

        // cc-pane 事件子命令：先一次性读 stdin → 上报状态机 → 调旧业务逻辑（如需）
        Commands::SessionInit => dispatch_with_business("session-init", DispatchKind::SessionStart),
        Commands::SessionResume => {
            dispatch_with_business("session-resume", DispatchKind::SessionStart)
        }
        Commands::ToolAfter => dispatch_with_business("tool-after", DispatchKind::PlanArchive),
        Commands::SessionEnd => {
            // Claude `/clear` is an identity transition, not process exit. Keep
            // it out of the state machine/OSC exit path and CAS-clear the old id.
            let mut raw = String::new();
            let _ = std::io::stdin().read_to_string(&mut raw);
            let is_clear = serde_json::from_str::<serde_json::Value>(&raw)
                .ok()
                .and_then(|payload| {
                    payload
                        .get("reason")
                        .and_then(serde_json::Value::as_str)
                        .map(|r| r == "clear")
                })
                .unwrap_or(false);
            if is_clear {
                session_start::clear_with_stdin(&raw);
            } else {
                dispatch_with_business_raw("session-end", DispatchKind::None, &raw);
            }
        }
        Commands::PromptBefore => dispatch_with_business("prompt-before", DispatchKind::None),
        Commands::ToolBefore => dispatch_with_business("tool-before", DispatchKind::None),
        Commands::TurnEnd => dispatch_with_business("turn-end", DispatchKind::None),
        Commands::BeforeCompact => dispatch_with_business("before-compact", DispatchKind::None),
        Commands::WaitingInput => dispatch_with_business("waiting-input", DispatchKind::None),
        Commands::Error => dispatch_with_business("error", DispatchKind::None),
    }
}

impl Commands {
    /// cc-pane 事件子命令的事件名（按 CLI 分发时用）；旧子命令返回 None。
    fn cc_pane_event_name(&self) -> Option<&'static str> {
        Some(match self {
            Commands::SessionInit => "session-init",
            Commands::SessionResume => "session-resume",
            Commands::SessionEnd => "session-end",
            Commands::PromptBefore => "prompt-before",
            Commands::ToolBefore => "tool-before",
            Commands::ToolAfter => "tool-after",
            Commands::TurnEnd => "turn-end",
            Commands::BeforeCompact => "before-compact",
            Commands::WaitingInput => "waiting-input",
            Commands::Error => "error",
            Commands::SessionStart
            | Commands::PlanArchive
            | Commands::Notify(_)
            | Commands::PermissionRequest
            | Commands::Statusline => return None,
        })
    }
}

/// cc-pane 事件子命令上报后要不要继续调旧业务逻辑。
enum DispatchKind {
    /// 不调旧逻辑（纯状态机上报）
    None,
    /// 上报后调 session_start::run_with_stdin（context 注入）
    SessionStart,
    /// 上报后调 plan_archive::run_with_stdin（plan 归档）
    PlanArchive,
}

/// cc-pane 事件子命令的统一入口：
/// stdin 只能读一次 → 读到 String → 既上报状态机又转发给旧业务。
fn dispatch_with_business(event_name: &str, kind: DispatchKind) {
    let mut raw = String::new();
    let _ = std::io::stdin().read_to_string(&mut raw);

    dispatch_with_business_raw(event_name, kind, &raw);
}

fn dispatch_with_business_raw(event_name: &str, kind: DispatchKind, raw: &str) {
    if !should_dispatch_event(event_name, raw) {
        return;
    }

    if events::dispatch::report_with_payload(event_name, raw) {
        println!(
            "{}",
            serde_json::json!({"hookSpecificOutput":{
                "hookEventName":"PreToolUse", "permissionDecision":"deny",
                "permissionDecisionReason":"当前 leader 为只读模式，请派发 worker 执行写操作。"
            }})
        );
        return;
    }

    // OSC in-band 通道：仅纯状态子命令与 stdout 无输出的业务子命令可发
    // （terminalSequence JSON 必须独占 stdout；session-init/resume 的
    //  context 注入是纯文本 stdout，不能混）。
    match kind {
        DispatchKind::None | DispatchKind::PlanArchive => {
            events::dispatch::emit_terminal_sequence(event_name);
        }
        DispatchKind::SessionStart => {}
    }

    match kind {
        DispatchKind::None => {}
        DispatchKind::SessionStart => session_start::run_with_stdin(raw),
        DispatchKind::PlanArchive => plan_archive::run_with_stdin(raw),
    }
}

fn should_dispatch_event(event_name: &str, raw_stdin: &str) -> bool {
    match event_name {
        "session-end" => {
            let Ok(payload) = serde_json::from_str::<serde_json::Value>(raw_stdin) else {
                return true;
            };
            !matches!(
                payload.get("reason").and_then(serde_json::Value::as_str),
                Some("clear" | "prompt_input_exit")
            )
        }
        "waiting-input" => should_dispatch_waiting_input(raw_stdin),
        "turn-end" => !has_pending_background_agents(raw_stdin),
        _ => true,
    }
}

/// Claude Code 主会话结束一轮时，后台子 agent 可能还在跑（Stop payload 的
/// `background_tasks`，Claude Code 2.1.3xx 实测：`{type:"subagent",status:"running",...}`）。
/// 这时主会话只是在等它们，任务没完：不上报 turn-end，状态停在忙碌、不弹「完成」。
/// 子 agent 跑完会唤醒主会话再跑一轮，那一轮的 Stop 列表为空，照常上报。
///
/// 后台 shell（`type:"shell"`）不算：开着 dev server 之类的长命令很常见，算进去
/// 就永远收不到完成通知。Claude Code 自己的「Waiting for N agents」也只数 agent。
fn has_pending_background_agents(raw_stdin: &str) -> bool {
    let Ok(payload) = serde_json::from_str::<serde_json::Value>(raw_stdin) else {
        return false;
    };
    let Some(tasks) = payload
        .get("background_tasks")
        .and_then(serde_json::Value::as_array)
    else {
        return false;
    };
    tasks.iter().any(|task| {
        let field = |key: &str| task.get(key).and_then(serde_json::Value::as_str);
        field("status") == Some("running") && field("type") != Some("shell")
    })
}

/// Notification → waiting-input 的例行噪声过滤（对齐 Orca 的丢弃规则）。
///
/// 三类不上报：
/// - grok 每个工具前都发的「Tool permission requested」（bypass 模式也发，
///   进度已由 tool-before/after 覆盖）——grok 经 Claude 兼容层执行同一份
///   hooks，这条不滤会把「正在跑工具」弹成「需要你输入」；
/// - `idle_prompt` 类型（旧 matcher 装出去的存量条目）：输入框闲置 60s 是
///   「人走开了」不是「agent 卡住了」；
/// - TUI composer 空闲文案（type your message 等）。
fn should_dispatch_waiting_input(raw_stdin: &str) -> bool {
    let Ok(payload) = serde_json::from_str::<serde_json::Value>(raw_stdin) else {
        return true;
    };
    let notification_type = payload
        .get("notificationType")
        .or_else(|| payload.get("notification_type"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or("");
    if notification_type == "idle_prompt" {
        return false;
    }
    let message = payload
        .get("message")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    if message == "tool permission requested" {
        return false;
    }
    const IDLE_COMPOSER_MARKERS: &[&str] = &["type your message", "ask a side question"];
    !IDLE_COMPOSER_MARKERS.iter().any(|m| message.contains(m))
}

#[cfg(test)]
#[path = "main_tests.rs"]
mod tests;
