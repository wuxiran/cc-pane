//! 项目级 hook：`.claude/settings.local.json` 的 hook 条目

use super::ClaudeAdapter;
use crate::hook_command::{claude_hook_invocation, hook_entry_command};
use anyhow::{Context, Result};
use std::fs;
use std::path::{Path, PathBuf};

pub(super) const HOOK_BINARY_NAME: &str = "cc-panes-cli-hook";
pub(super) const LEGACY_HOOK_BINARY_NAME: &str = "cc-panes-hook";
const LEGACY_PYTHON_FILES: &[&str] = &["ccpanes-inject.py", "ccpanes-plan-archive.py"];

pub(super) struct HookDef {
    pub(super) name: &'static str,
    pub(super) subcommand: &'static str,
    pub(super) event: &'static str,
    pub(super) matcher: &'static str,
    pub(super) timeout: u32,
    pub(super) label: &'static str,
}

pub(super) const HOOK_DEFS: &[HookDef] = &[
    // 阶段 2.5：subcommand 改用 cc-pane 事件名。
    // 旧二进制（不识别 cc-pane 事件子命令）会因 clap 报错而 exit 1，
    // 但 hook 配置里的 timeout 兜底；新二进制走 dispatch_with_business
    // → 上报状态机 + 调旧业务逻辑（context 注入 / plan 归档）。
    HookDef {
        name: "session-inject",
        subcommand: "session-init",
        event: "SessionStart",
        matcher: "startup",
        timeout: 10,
        label: "Context Inject (Init)",
    },
    HookDef {
        name: "session-resume-inject",
        subcommand: "session-resume",
        event: "SessionStart",
        matcher: "resume|compact|clear",
        timeout: 10,
        label: "Context Inject (Resume)",
    },
    HookDef {
        name: "plan-archive",
        subcommand: "tool-after",
        event: "PostToolUse",
        matcher: "",
        timeout: 5,
        label: "Plan Archive",
    },
    // ============ 阶段 2 状态机驱动 hook ============
    HookDef {
        name: "state-prompt-before",
        subcommand: "prompt-before",
        event: "UserPromptSubmit",
        matcher: "",
        timeout: 10,
        label: "State: prompt before",
    },
    HookDef {
        name: "state-tool-before",
        subcommand: "tool-before",
        event: "PreToolUse",
        matcher: "",
        timeout: 60,
        label: "State: tool before",
    },
    HookDef {
        name: "state-turn-end",
        subcommand: "turn-end",
        event: "Stop",
        matcher: "",
        timeout: 10,
        label: "State: turn end",
    },
    HookDef {
        name: "state-before-compact",
        subcommand: "before-compact",
        event: "PreCompact",
        matcher: "manual|auto",
        timeout: 15,
        label: "State: before compact",
    },
    HookDef {
        name: "state-waiting-input",
        subcommand: "waiting-input",
        event: "Notification",
        // 只收「agent 真的被挡住、在等人拍板」的两类。三类历史误收已移除：
        //   idle_prompt          —— 输入框闲置 60s 才发，是「人走开了」不是「agent 卡住了」；
        //                           turn_end 已经通知过一次，这条纯属第二次打扰。
        //   elicitation_complete —— 对话框**结束**事件，语义与 WaitingInput 相反；
        //   elicitation_response —— 用户**已回答**事件，同上。
        // 后两类会在人答完之后把会话重新标成 WaitingInput（状态卡住 + 再弹一条），
        // 一次问答因此至少产出两条通知。清除靠后续正常事件（tool-before/turn-end）自然推进。
        matcher: "permission_prompt|elicitation_dialog",
        timeout: 5,
        label: "State: waiting input",
    },
    HookDef {
        name: "state-error",
        subcommand: "error",
        event: "StopFailure",
        matcher: "",
        timeout: 5,
        label: "State: error",
    },
    HookDef {
        name: "state-session-end",
        subcommand: "session-end",
        event: "SessionEnd",
        matcher: "",
        timeout: 5,
        label: "State: session end",
    },
    HookDef {
        name: "task-queue-permission-request",
        subcommand: "permission-request",
        event: "PermissionRequest",
        matcher: "",
        // 普通请求 750ms 内返回；交给 leader 审时最多等 2 分钟（docs/120），这里留余量。
        timeout: 135,
        label: "Task queue: permission request",
    },
];

impl ClaudeAdapter {
    pub(super) fn get_settings_path(project_path: &Path) -> PathBuf {
        project_path.join(".claude").join("settings.local.json")
    }

    fn get_legacy_hooks_dir(project_path: &Path) -> PathBuf {
        project_path.join(".claude").join("hooks")
    }

    pub(super) fn read_settings(settings_path: &Path) -> Result<serde_json::Value> {
        if settings_path.exists() {
            let content = fs::read_to_string(settings_path)?;
            // 解析失败必须中止 sync，绝不能回退空对象——那会在随后的 write 里
            // 把用户整份 settings.local.json（含 permissions）静默清空。
            // 宁可这次 hook 缺席，也不能吞掉用户配置。
            serde_json::from_str(&content).with_context(|| {
                format!(
                    "failed to parse {} (refusing to overwrite user settings)",
                    settings_path.display()
                )
            })
        } else {
            Ok(serde_json::json!({}))
        }
    }

    pub(super) fn write_settings(settings_path: &Path, settings: &serde_json::Value) -> Result<()> {
        if let Some(parent) = settings_path.parent() {
            fs::create_dir_all(parent)?;
        }
        // 原子写：settings.local.json 是 read-modify-write 的用户文件，
        // 裸 fs::write 在并发/中断下会留半截 JSON（对齐用户全局路径的纪律）
        crate::fs_atomic::write_atomic(settings_path, serde_json::to_string_pretty(settings)?)?;
        Ok(())
    }

    pub(super) fn cleanup_legacy_python_scripts(project_path: &Path) {
        let hooks_dir = Self::get_legacy_hooks_dir(project_path);
        for file in LEGACY_PYTHON_FILES {
            let path = hooks_dir.join(file);
            if path.exists() {
                let _ = fs::remove_file(path);
            }
        }
    }

    pub(super) fn build_hook_entry(binary_path: &Path, def: &HookDef) -> serde_json::Value {
        let invocation = claude_hook_invocation(binary_path, def.subcommand);
        let mut hook = serde_json::json!({
            "type": "command",
            "command": invocation.command,
            "timeout": def.timeout,
            "async": def.event != "PermissionRequest"
        });
        if let Some(args) = invocation.args {
            hook["args"] = args.into();
        }
        if !invocation.guarded {
            // 卸载后程序不在了也不能挡住用户：没装 Git 的 Windows 上，权限 hook 失败默认会拦下操作。
            hook["onFailure"] = "continue".into();
        }
        serde_json::json!({ "matcher": def.matcher, "hooks": [hook] })
    }

    pub(super) fn is_ccpanes_hook_entry(entry: &serde_json::Value) -> bool {
        entry
            .get("hooks")
            .and_then(|hooks| hooks.as_array())
            .map(|items| {
                items.iter().any(|hook| {
                    hook.get("command")
                        .and_then(|cmd| cmd.as_str())
                        .map(|cmd| {
                            cmd.contains(HOOK_BINARY_NAME) || cmd.contains(LEGACY_HOOK_BINARY_NAME)
                        })
                        .unwrap_or(false)
                })
            })
            .unwrap_or(false)
    }

    pub(super) fn merge_ccpanes_hook_entry(
        hooks_obj: &mut serde_json::Map<String, serde_json::Value>,
        def: &HookDef,
        entry: serde_json::Value,
    ) {
        // 提取本次 entry 的 (matcher, subcommand) 作为去重 key。
        // 同一 event 下允许多个 ccpanes hook 共存（matcher 或 subcommand 不同）；
        // 仅当 matcher 与 subcommand 都匹配时才视为重复，覆盖之。
        if let Some(entries) = hooks_obj
            .entry(def.event.to_string())
            .or_insert_with(|| serde_json::json!([]))
            .as_array_mut()
        {
            entries.retain(|existing| !Self::ccpanes_hook_entry_matches_def(existing, def));
            entries.push(entry);
        }
    }

    fn ccpanes_hook_entry_matches_def(entry: &serde_json::Value, def: &HookDef) -> bool {
        if !Self::is_ccpanes_hook_entry(entry) {
            return false;
        }
        let matcher = entry.get("matcher").and_then(|v| v.as_str()).unwrap_or("");
        if matcher != def.matcher && !Self::legacy_matchers_for_def(def).contains(&matcher) {
            return false;
        }
        let command = entry
            .get("hooks")
            .and_then(|v| v.as_array())
            .and_then(|arr| arr.first())
            .and_then(hook_entry_command)
            .unwrap_or_default();
        std::iter::once(def.subcommand)
            .chain(Self::legacy_subcommands_for_def(def).iter().copied())
            .any(|subcommand| command.contains(subcommand))
    }

    fn legacy_subcommands_for_def(def: &HookDef) -> &'static [&'static str] {
        match def.name {
            "session-inject" => &["session-start"],
            "plan-archive" => &["plan-archive"],
            _ => &[],
        }
    }

    fn legacy_matchers_for_def(def: &HookDef) -> &'static [&'static str] {
        match def.name {
            "session-inject" => &["startup|resume"],
            "session-resume-inject" => &["resume|compact"],
            // 旧五类 matcher（含 idle_prompt）：不登记在这里的话，sync 认不出旧
            // 条目是我们的，清不掉也升不了级——旧 entry 带着 idle_prompt 继续
            // 误报「需要你输入」（输入框闲置 ≠ agent 卡住），且 grok 经 Claude
            // 兼容层执行同一份 hooks 时同样中招。
            "state-waiting-input" => {
                &["permission_prompt|elicitation_dialog|elicitation_complete|elicitation_response|idle_prompt"]
            }
            _ => &[],
        }
    }

    pub(super) fn unregister_ccpanes_hook_entries_for_def(
        hooks_obj: &mut serde_json::Map<String, serde_json::Value>,
        def: &HookDef,
    ) {
        // 仅剔除与该 def 完全对应的 ccpanes hook entry（matcher + subcommand 都匹配）。
        if let Some(entries) = hooks_obj
            .get_mut(def.event)
            .and_then(|value| value.as_array_mut())
        {
            entries.retain(|entry| !Self::ccpanes_hook_entry_matches_def(entry, def));
        }
    }

    #[allow(dead_code)]
    fn unregister_ccpanes_hook_entries(
        hooks_obj: &mut serde_json::Map<String, serde_json::Value>,
        event: &str,
    ) {
        if let Some(entries) = hooks_obj
            .get_mut(event)
            .and_then(|value| value.as_array_mut())
        {
            entries.retain(|entry| !Self::is_ccpanes_hook_entry(entry));
        }
    }

    pub(super) fn hook_enabled_in_settings(settings: &serde_json::Value, def: &HookDef) -> bool {
        let entries = match settings
            .get("hooks")
            .and_then(|hooks| hooks.get(def.event))
            .and_then(|value| value.as_array())
        {
            Some(entries) => entries,
            None => return false,
        };

        entries.iter().any(|entry| {
            entry
                .get("hooks")
                .and_then(|hooks| hooks.as_array())
                .map(|items| {
                    items.iter().any(|hook| {
                        hook_entry_command(hook)
                            .map(|cmd| {
                                (cmd.contains(HOOK_BINARY_NAME)
                                    || cmd.contains(LEGACY_HOOK_BINARY_NAME))
                                    && cmd.contains(def.subcommand)
                            })
                            .unwrap_or(false)
                    })
                })
                .unwrap_or(false)
        })
    }
}

#[cfg(test)]
#[path = "hooks_tests.rs"]
mod tests;
