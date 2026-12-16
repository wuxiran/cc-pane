//! 项目级 hook：`.codex/hooks.json` 与 `[features]` 开关

use super::CodexAdapter;
use crate::{build_guarded_hook_command, resolve_executable, HookCommandShell, ProjectHookStatus};
use anyhow::{anyhow, Result};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

pub(super) const HOOK_BINARY_NAME: &str = "cc-panes-cli-hook";
pub(super) const LEGACY_HOOK_BINARY_NAME: &str = "cc-panes-hook";

const TOOL_UNSUPPORTED_ON_WINDOWS: &str = "Codex project hooks are not supported on Windows.";
const DOT_CODEX_FILE_CONFLICT: &str =
    "Project root contains a file named .codex, so Codex project hooks cannot be configured.";

pub(super) struct HookDef {
    pub(super) name: &'static str,
    pub(super) subcommand: &'static str,
    pub(super) event: &'static str,
    pub(super) matcher: &'static str,
    pub(super) timeout: u32,
    pub(super) label: &'static str,
    pub(super) supported: bool,
    pub(super) reason: Option<&'static str>,
    /// 用户没设置过时是否写入。新增事件必须是 `false`：hooks.json 一变，Codex 就停在
    /// 「Hooks need review」等人确认，无人值守的派工会卡死（0.177.4 实测）。
    pub(super) default_enabled: bool,
}

pub(super) const HOOK_DEFS: &[HookDef] = &[
    HookDef {
        name: "session-inject",
        subcommand: "session-init",
        event: "SessionStart",
        matcher: "startup|resume",
        timeout: 10,
        label: "Context Inject",
        supported: true,
        reason: None,
        default_enabled: true,
    },
    HookDef {
        name: "plan-archive",
        subcommand: "tool-after",
        event: "PostToolUse",
        matcher: "Bash",
        timeout: 5,
        // 0.12.22：翻开 PostToolUse。payload 经 /api/hook-event 进 orchestrator，
        // 重负载命令台账靠它记录 Bash 命令（Codex 没有 PreToolUse，时长由采样器补）。
        label: "Tool After",
        supported: true,
        reason: None,
        default_enabled: true,
    },
    // 可选：开始 / 结束平时由 Codex 自报的终端状态给出（`terminal_state`），
    // 这两个 hook 只多带 prompt 与回复原文。
    HookDef {
        name: "prompt-submit",
        subcommand: "prompt-before",
        event: "UserPromptSubmit",
        matcher: "",
        timeout: 5,
        label: "Prompt Submit",
        supported: true,
        reason: None,
        default_enabled: false,
    },
    HookDef {
        name: "turn-end",
        subcommand: "turn-end",
        event: "Stop",
        matcher: "",
        timeout: 5,
        label: "Turn End",
        supported: true,
        reason: None,
        default_enabled: false,
    },
];

impl CodexAdapter {
    fn project_codex_dir(project_path: &Path) -> PathBuf {
        project_path.join(".codex")
    }

    fn config_path(project_path: &Path) -> PathBuf {
        Self::project_codex_dir(project_path).join("config.toml")
    }

    pub(super) fn hooks_path(project_path: &Path) -> PathBuf {
        Self::project_codex_dir(project_path).join("hooks.json")
    }

    fn project_path_conflict_reason(project_path: &Path) -> Option<String> {
        let codex_path = project_path.join(".codex");
        if codex_path.is_file() {
            return Some(DOT_CODEX_FILE_CONFLICT.to_string());
        }

        None
    }

    pub(super) fn project_unsupported_reason(project_path: &Path) -> Option<String> {
        if cfg!(windows) {
            return Some(TOOL_UNSUPPORTED_ON_WINDOWS.to_string());
        }

        Self::project_path_conflict_reason(project_path)
    }

    fn build_hook_command(binary_path: &Path, def: &HookDef, shell: HookCommandShell) -> String {
        build_guarded_hook_command(binary_path, def.subcommand, shell)
    }

    pub(super) fn unsupported_statuses(reason: &str) -> Vec<ProjectHookStatus> {
        HOOK_DEFS
            .iter()
            .map(|def| ProjectHookStatus {
                name: def.name.to_string(),
                label: def.label.to_string(),
                enabled: false,
                supported: false,
                reason: Some(reason.to_string()),
            })
            .collect()
    }

    pub(super) fn read_hooks_json(project_path: &Path) -> Result<serde_json::Value> {
        let path = Self::hooks_path(project_path);
        if !path.exists() {
            return Ok(serde_json::json!({}));
        }
        let content = fs::read_to_string(path)?;
        Ok(serde_json::from_str(&content)?)
    }

    pub(super) fn write_hooks_json(project_path: &Path, value: &serde_json::Value) -> Result<()> {
        let codex_dir = Self::project_codex_dir(project_path);
        fs::create_dir_all(&codex_dir)?;
        // 原子写：并发/中断下不留半截 JSON（对齐用户全局路径的纪律）
        crate::fs_atomic::write_atomic(
            &Self::hooks_path(project_path),
            serde_json::to_string_pretty(value)?,
        )?;
        Ok(())
    }

    pub(super) fn hook_enabled_in_json(hooks_json: &serde_json::Value, def: &HookDef) -> bool {
        hooks_json
            .get("hooks")
            .and_then(|hooks| hooks.get(def.event))
            .and_then(|entries| entries.as_array())
            .map(|entries| {
                entries.iter().any(|entry| {
                    entry
                        .get("hooks")
                        .and_then(|hooks| hooks.as_array())
                        .map(|items| {
                            items.iter().any(|hook| {
                                hook.get("command")
                                    .and_then(|cmd| cmd.as_str())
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
            })
            .unwrap_or(false)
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

    fn merge_hook_entry(
        hooks_obj: &mut serde_json::Map<String, serde_json::Value>,
        event: &str,
        entry: serde_json::Value,
    ) {
        if let Some(entries) = hooks_obj
            .entry(event.to_string())
            .or_insert_with(|| serde_json::json!([]))
            .as_array_mut()
        {
            entries.retain(|existing| !Self::is_ccpanes_hook_entry(existing));
            entries.push(entry);
        }
    }

    fn remove_hook_entries(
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

    fn read_config_toml(project_path: &Path) -> Result<toml::Value> {
        let path = Self::config_path(project_path);
        if !path.exists() {
            return Ok(toml::Value::Table(Default::default()));
        }
        let content = fs::read_to_string(path)?;
        Ok(toml::from_str(&content)?)
    }

    fn write_config_toml(project_path: &Path, value: &toml::Value) -> Result<()> {
        let codex_dir = Self::project_codex_dir(project_path);
        fs::create_dir_all(&codex_dir)?;
        // 原子写：并发/中断下不留半截 TOML（对齐用户全局路径的纪律）
        crate::fs_atomic::write_atomic(
            &Self::config_path(project_path),
            toml::to_string_pretty(value)?,
        )?;
        Ok(())
    }

    fn ensure_hooks_feature(project_path: &Path) -> Result<()> {
        let mut config = Self::read_config_toml(project_path)?;
        let table = config
            .as_table_mut()
            .ok_or_else(|| anyhow!("Codex config root must be a TOML table"))?;
        let features = table
            .entry("features")
            .or_insert_with(|| toml::Value::Table(Default::default()));
        let features_table = features
            .as_table_mut()
            .ok_or_else(|| anyhow!("Codex config [features] must be a TOML table"))?;
        Self::apply_hooks_feature_keys(features_table, Self::codex_uses_hooks_key_only());
        Self::write_config_toml(project_path, &config)
    }

    /// 按 `hooks_only` 写 `[features]` 下的 hooks 相关键（纯函数，便于确定性单测）：
    /// - `hooks_only=true`（Codex >= 0.135）：只写新 `hooks`，并清除已废弃的 `codex_hooks`，
    ///   避免 0.136 的 deprecated 警告。
    /// - `hooks_only=false`（旧版 / 版本探测失败）：双写 `hooks` + `codex_hooks`，确保旧版
    ///   Codex 仍能识别 hook（保守、不丢功能）。
    fn apply_hooks_feature_keys(features_table: &mut toml::value::Table, hooks_only: bool) {
        features_table.insert("hooks".to_string(), toml::Value::Boolean(true));
        if hooks_only {
            features_table.remove("codex_hooks");
        } else {
            features_table.insert("codex_hooks".to_string(), toml::Value::Boolean(true));
        }
    }

    /// 是否采用「仅新 hooks 键」写法：探测 host `codex --version` 是否 >= 0.135，
    /// 进程内缓存只跑一次。探测失败 / 无法解析版本 → false（保守双写）。
    /// 注：WSL 启动写的 config 由 WSL 内 codex 读取，此处以 host codex 版本近似（host 与
    /// WSL 的 codex 通常同源）；探测失败回退双写对两侧都安全，不会让旧版丢 hook。
    fn codex_uses_hooks_key_only() -> bool {
        use std::sync::OnceLock;
        static CACHE: OnceLock<bool> = OnceLock::new();
        *CACHE.get_or_init(|| {
            Self::detect_host_codex_version()
                .map(|(major, minor)| (major, minor) >= (0, 135))
                .unwrap_or(false)
        })
    }

    /// 跑 host `codex --version` 并解析 `(major, minor)`；失败返回 None。
    fn detect_host_codex_version() -> Option<(u32, u32)> {
        let path = resolve_executable("codex").ok()?;
        let mut cmd = std::process::Command::new(path);
        cmd.arg("--version");
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        let output = cmd.output().ok()?;
        if !output.status.success() {
            return None;
        }
        Self::parse_codex_version(&String::from_utf8_lossy(&output.stdout))
    }

    /// 从 `codex-cli 0.136.0` 之类文本中解析首个 `X.Y` 版本号。
    fn parse_codex_version(text: &str) -> Option<(u32, u32)> {
        for token in text.split_whitespace() {
            let cleaned = token.trim_matches(|c: char| !c.is_ascii_digit() && c != '.');
            let mut parts = cleaned.split('.');
            if let (Some(major), Some(minor)) = (parts.next(), parts.next()) {
                if let (Ok(major), Ok(minor)) = (major.parse::<u32>(), minor.parse::<u32>()) {
                    return Some((major, minor));
                }
            }
        }
        None
    }

    /// hooks.json 里一条 CC-Panes hook；WSL 启动（`allow_windows_host`）总用 POSIX 写法。
    fn build_hook_entry(
        hook_binary_path: &Path,
        def: &HookDef,
        allow_windows_host: bool,
    ) -> serde_json::Value {
        let shell = if allow_windows_host || !cfg!(windows) {
            HookCommandShell::Posix
        } else {
            HookCommandShell::Windows
        };
        let command = Self::build_hook_command(hook_binary_path, def, shell);
        let mut entry = serde_json::json!({
            "hooks": [{
                "type": "command",
                "command": command,
                "timeout": def.timeout,
                "statusMessage": "CC-Panes hook"
            }]
        });
        if !def.matcher.is_empty() {
            entry["matcher"] = def.matcher.into();
        }
        entry
    }

    pub(super) fn sync_project_hooks_inner(
        &self,
        project_path: &Path,
        hook_binary_path: Option<&Path>,
        desired: &HashMap<String, bool>,
        allow_windows_host: bool,
    ) -> Result<()> {
        let unsupported = if allow_windows_host {
            Self::project_path_conflict_reason(project_path)
        } else {
            Self::project_unsupported_reason(project_path)
        };
        if let Some(reason) = unsupported {
            return Err(anyhow!(reason));
        }

        let session_enabled = desired.get("session-inject").copied().unwrap_or(true);
        if session_enabled && hook_binary_path.is_none() {
            return Err(anyhow!("cc-panes-cli-hook binary not found"));
        }

        Self::ensure_hooks_feature(project_path)?;

        let mut hooks_json = Self::read_hooks_json(project_path)?;
        let hooks_root = hooks_json
            .as_object_mut()
            .ok_or_else(|| anyhow!("Codex hooks.json root must be a JSON object"))?
            .entry("hooks")
            .or_insert_with(|| serde_json::json!({}));
        let hooks_obj = hooks_root
            .as_object_mut()
            .ok_or_else(|| anyhow!("Codex hooks field must be a JSON object"))?;

        for def in HOOK_DEFS {
            if !def.supported {
                Self::remove_hook_entries(hooks_obj, def.event);
                continue;
            }

            if desired
                .get(def.name)
                .copied()
                .unwrap_or(def.default_enabled)
            {
                let entry = Self::build_hook_entry(
                    hook_binary_path.expect("checked above when session hook enabled"),
                    def,
                    allow_windows_host,
                );
                Self::merge_hook_entry(hooks_obj, def.event, entry);
            } else {
                Self::remove_hook_entries(hooks_obj, def.event);
            }
        }

        hooks_obj.retain(|_, value| {
            value
                .as_array()
                .map(|items| !items.is_empty())
                .unwrap_or(true)
        });
        Self::write_hooks_json(project_path, &hooks_json)
    }

    /// Sync hooks for a Codex process that will run inside WSL while the
    /// CC-Panes host is Windows. The project path is still written by the host,
    /// but the hook command itself must be executable from WSL.
    pub fn sync_project_hooks_for_wsl_launch(
        &self,
        project_path: &Path,
        hook_binary_path: &Path,
        desired: &HashMap<String, bool>,
    ) -> Result<()> {
        self.sync_project_hooks_inner(project_path, Some(hook_binary_path), desired, true)
    }
}

#[cfg(test)]
#[path = "hooks_tests.rs"]
mod tests;
