//! 从终端文字推断会话状态（没有 hook 时的兜底）。

use super::*;

/// 剥离 ANSI 转义序列，返回纯文本
pub(super) fn strip_ansi(data: &str) -> String {
    let bytes = strip_ansi_escapes::strip(data.as_bytes());
    String::from_utf8_lossy(&bytes).to_string()
}

/// 剥离 ANSI 转义序列，保留纯文本
///
/// 处理以下序列类型：
/// - CSI: `ESC[` 后跟参数字节 (0x30-0x3F)、中间字节 (0x20-0x2F)、终止字节 (0x40-0x7E)
/// - OSC: `ESC]` 后跟内容直到 ST (`ESC\`) 或 BEL (0x07)
/// - 其他双字符 ESC 序列: `ESC` + 0x40-0x5F 范围字符
pub(super) fn strip_ansi_escapes(s: &str) -> String {
    let bytes = s.as_bytes();
    let len = bytes.len();
    let mut result = Vec::with_capacity(len);
    let mut i = 0;

    while i < len {
        if bytes[i] == 0x1B {
            // ESC
            if i + 1 < len {
                match bytes[i + 1] {
                    b'[' => {
                        // CSI sequence: ESC[ params intermediate final
                        i += 2;
                        // 跳过参数字节 0x30-0x3F
                        while i < len && (0x30..=0x3F).contains(&bytes[i]) {
                            i += 1;
                        }
                        // 跳过中间字节 0x20-0x2F
                        while i < len && (0x20..=0x2F).contains(&bytes[i]) {
                            i += 1;
                        }
                        // 跳过终止字节 0x40-0x7E
                        if i < len && (0x40..=0x7E).contains(&bytes[i]) {
                            i += 1;
                        }
                    }
                    b']' => {
                        // OSC sequence: ESC] ... (ST or BEL)
                        i += 2;
                        while i < len {
                            if bytes[i] == 0x07 {
                                // BEL terminates OSC
                                i += 1;
                                break;
                            }
                            if bytes[i] == 0x1B && i + 1 < len && bytes[i + 1] == b'\\' {
                                // ST (ESC\) terminates OSC
                                i += 2;
                                break;
                            }
                            i += 1;
                        }
                    }
                    0x40..=0x5F => {
                        // 其他双字符 ESC 序列 (Fe sequences)
                        i += 2;
                    }
                    _ => {
                        // 未知 ESC 序列，跳过 ESC 本身
                        i += 1;
                    }
                }
            } else {
                // 末尾孤立 ESC
                i += 1;
            }
        } else {
            result.push(bytes[i]);
            i += 1;
        }
    }

    String::from_utf8_lossy(&result).to_string()
}

/// Infer status and notification strength from the same ANSI-free text view.
/// Keep this on the reader: status, replay sequence and output must stay ordered.
pub(super) fn infer_status_with_strength(output: &str) -> (SessionStatus, bool) {
    let clean = strip_ansi_escapes(output);
    let trimmed = clean.trim();
    let tail_lower = terminal_tail_lower(trimmed, 2048);
    let line = trimmed.lines().last().unwrap_or_default().trim();
    let explicit_wait = cursor_agent_waiting_input(&tail_lower);
    let confirmation = line.ends_with("[Y/n]") || line.ends_with("[y/N]");
    // Preserve the existing priority: explicit waiting > tool > thinking > prompt.
    let status = if explicit_wait {
        SessionStatus::WaitingInput
    } else if cursor_agent_tool_running(&tail_lower) {
        SessionStatus::ToolRunning
    } else if cursor_agent_thinking(&tail_lower) {
        SessionStatus::Thinking
    } else if confirmation
        || line.ends_with('?')
        || ["$", "#", ">", "❯", "λ", "PS>", ">>>", "..."]
            .iter()
            .any(|prompt| line.ends_with(prompt))
    {
        SessionStatus::WaitingInput
    } else {
        SessionStatus::Active
    };
    (status, explicit_wait || confirmation)
}

#[cfg(test)]
pub(super) fn infer_status(output: &str) -> SessionStatus {
    infer_status_with_strength(output).0
}

/// Only explicit approvals notify; weak shell/TUI prompts only update the badge.
#[cfg(test)]
pub(super) fn inferred_waiting_is_strong(output: &str) -> bool {
    infer_status_with_strength(output).1
}

/// Codex 会频繁按原始 PTY chunk 局部重绘。单个弱提示或强提示帧不足以证明
/// TUI 已稳定等待输入；只有连续两个强提示帧才允许状态进入 WaitingInput。
/// 其他 CLI 保留既有的逐 chunk 推断行为。
pub(super) fn stabilize_codex_waiting_status(
    cli_tool: CliTool,
    inferred: SessionStatus,
    strong_waiting: bool,
    strong_streak: &mut u8,
) -> SessionStatus {
    if cli_tool != CliTool::Codex {
        *strong_streak = 0;
        return inferred;
    }

    if inferred != SessionStatus::WaitingInput || !strong_waiting {
        *strong_streak = 0;
        return if inferred == SessionStatus::WaitingInput {
            SessionStatus::Active
        } else {
            inferred
        };
    }

    *strong_streak = strong_streak.saturating_add(1);
    if *strong_streak >= 2 {
        SessionStatus::WaitingInput
    } else {
        SessionStatus::Active
    }
}

pub(super) fn terminal_tail_lower(clean: &str, max_bytes: usize) -> String {
    let bytes = clean.as_bytes();
    let start = bytes.len().saturating_sub(max_bytes);
    let mut i = start;
    while i < bytes.len() && (bytes[i] & 0b1100_0000) == 0b1000_0000 {
        i += 1;
    }
    clean.get(i..).unwrap_or(clean).to_ascii_lowercase()
}

/// Cursor Agent TUI 等人提示（Workspace Trust / shell 审批 / 输入框）。
pub(super) fn cursor_agent_waiting_input(tail_lower: &str) -> bool {
    const MARKERS: &[&str] = &[
        "workspace trust",
        "trust this workspace",
        "trust the workspace",
        "run everything",
        "add to allowlist",
        "command approval",
        "needs your approval",
        "waiting for approval",
        "press a to trust",
        "waiting for input",
        "type a message",
        // Codex approval overlays (issue #64-#4): no hook reports these.
        "mcp server to run tool",
        "would you like to run the following command",
        "would you like to make the following edits",
    ];
    MARKERS.iter().any(|m| tail_lower.contains(m))
}

/// Cursor 工具执行中：只认完整短语，不认单独 "running"。
pub(super) fn cursor_agent_tool_running(tail_lower: &str) -> bool {
    const MARKERS: &[&str] = &[
        "running tool",
        "calling tool",
        "tool call",
        "executing command",
        "running command",
        "shell: ",
        "running shell",
    ];
    MARKERS.iter().any(|m| tail_lower.contains(m))
}

/// Cursor 思考中：避免单字 "thinking" 帧动画；要成短语。
pub(super) fn cursor_agent_thinking(tail_lower: &str) -> bool {
    const MARKERS: &[&str] = &[
        "thinking…",
        "thinking...",
        "reasoning…",
        "reasoning...",
        "planning next",
        "considering",
    ];
    MARKERS.iter().any(|m| tail_lower.contains(m))
}
