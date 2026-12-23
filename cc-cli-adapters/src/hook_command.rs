//! CC-Panes 自己的 hook 命令行：各 CLI 用不同的 shell 执行它，写法只在这里定。

use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HookCommandShell {
    Posix,
    Windows,
}

/// 生成 hook 命令行。
///
/// 对外开放是因为 dsh 也要这个形态：它的 `dsh-hooks-claude-code` 桥读的是
/// Claude Code 形状的 `hooks.json`，命令串必须与我们写给 Claude 的一致。
///
/// Windows 上执行它的可能是 Git Bash、PowerShell 或 cmd（Claude Code 2.1.47 起用前两个），
/// 所以不能用任何一家的条件语法：只写「程序 子命令」，路径用正斜杠。
pub fn build_guarded_hook_command(
    binary_path: &Path,
    subcommand: &str,
    shell: HookCommandShell,
) -> String {
    match shell {
        HookCommandShell::Posix => {
            let path = binary_path.to_string_lossy();
            let quoted = format!("'{}'", path.replace('\'', "'\\''"));
            format!("if [ -x {quoted} ]; then {quoted} {subcommand}; fi")
        }
        HookCommandShell::Windows => {
            let path = forward_slashes(binary_path);
            if needs_quotes(&path) {
                // Git Bash 和 cmd 认；PowerShell 把带引号的路径当字符串，跑不了。
                format!("\"{path}\" {subcommand}")
            } else {
                format!("{path} {subcommand}")
            }
        }
    }
}

/// 写进 Claude hook 条目的 `command` 和可选的 `args`。
#[derive(Debug, PartialEq)]
pub(crate) struct ClaudeHookInvocation {
    pub command: String,
    pub args: Option<Vec<String>>,
    /// 程序不存在时静默退出。Windows 的写法做不到。
    pub guarded: bool,
}

/// WSL 里的 Claude 拿到的是 `/mnt/...` 路径，由 `sh` 执行，所以按路径而不是按宿主系统选写法。
///
/// 路径带空格等字符时没有一种写法能同时过 Git Bash 和 PowerShell，改用 `args`
/// 直接启动程序、不经过 shell（需要 Claude Code 2.1.139）。
pub(crate) fn claude_hook_invocation(binary_path: &Path, subcommand: &str) -> ClaudeHookInvocation {
    let shell = shell_for_path(binary_path);
    if shell == HookCommandShell::Windows {
        let path = forward_slashes(binary_path);
        if needs_quotes(&path) {
            return ClaudeHookInvocation {
                command: path,
                args: Some(vec![subcommand.to_string()]),
                guarded: false,
            };
        }
    }
    ClaudeHookInvocation {
        command: build_guarded_hook_command(binary_path, subcommand, shell),
        args: None,
        guarded: shell == HookCommandShell::Posix,
    }
}

/// Claude 的 statusLine 只有 `command`，没有 `args`。路径要加引号、又没有 Git Bash 时返回 `None`。
pub(crate) fn claude_statusline_command(
    binary_path: &Path,
    subcommand: &str,
    has_git_bash: impl FnOnce() -> bool,
) -> Option<String> {
    let shell = shell_for_path(binary_path);
    let runnable = shell == HookCommandShell::Posix
        || !needs_quotes(&forward_slashes(binary_path))
        || has_git_bash();
    runnable.then(|| build_guarded_hook_command(binary_path, subcommand, shell))
}

/// hook 条目的完整命令：`args` 形式下子命令不在 `command` 里。
pub(crate) fn hook_entry_command(hook: &serde_json::Value) -> Option<String> {
    let mut text = hook.get("command")?.as_str()?.to_string();
    for arg in hook
        .get("args")
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(serde_json::Value::as_str)
    {
        text.push(' ');
        text.push_str(arg);
    }
    Some(text)
}

/// 删掉 `is_ours(matcher, 命令)` 认出的 hook，返回是否有改动。用户可能把自己的命令加进了
/// 我们那一组，所以逐条删，整组空了才去掉外层。
pub(crate) fn remove_hooks(
    entries: &mut Vec<serde_json::Value>,
    is_ours: impl Fn(&str, &str) -> bool,
) -> bool {
    let mut changed = false;
    entries.retain_mut(|entry| {
        let matcher = entry
            .get("matcher")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("")
            .to_string();
        let Some(hooks) = entry
            .get_mut("hooks")
            .and_then(serde_json::Value::as_array_mut)
        else {
            return true;
        };
        let before = hooks.len();
        hooks.retain(|hook| {
            !hook_entry_command(hook).is_some_and(|command| is_ours(&matcher, &command))
        });
        let removed = hooks.len() != before;
        changed |= removed;
        !(removed && hooks.is_empty())
    });
    changed
}

/// 是不是当前写法。旧的 Windows 写法（`if exist "C:\…"`、`"C:\…" 子命令`）都带反斜杠。
pub(crate) fn is_current_hook_command(command: &str) -> bool {
    let command = command.trim_start();
    command.starts_with("if [ -x ")
        || (cfg!(windows) && !command.contains('\\') && !command.starts_with("if exist "))
}

fn shell_for_path(binary_path: &Path) -> HookCommandShell {
    if binary_path.to_string_lossy().starts_with('/') {
        HookCommandShell::Posix
    } else {
        HookCommandShell::Windows
    }
}

fn forward_slashes(path: &Path) -> String {
    let path = path.to_string_lossy();
    path.strip_prefix(r"\\?\")
        .unwrap_or(&path)
        .replace('\\', "/")
}

/// 裸写在三种 shell 里都是一个普通单词的字符之外，一律要引号。
fn needs_quotes(path: &str) -> bool {
    !path
        .chars()
        .all(|c| c.is_alphanumeric() || matches!(c, '/' | ':' | '.' | '_' | '-'))
}

#[cfg(test)]
#[path = "hook_command_tests.rs"]
mod tests;
