//! 带存在性守卫的 hook 命令行

use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HookCommandShell {
    Posix,
    Windows,
}

/// 生成带存在性守卫的 hook 命令行。
///
/// 对外开放是因为 dsh 也要这个形态：它的 `dsh-hooks-claude-code` 桥读的是
/// Claude Code 形状的 `hooks.json`，命令串必须与我们写给 Claude 的一致
/// （守卫写法、Windows 上不能再套一层 `cmd.exe` 这两条尤其不能各写一份）。
pub fn build_guarded_hook_command(
    binary_path: &Path,
    subcommand: &str,
    shell: HookCommandShell,
) -> String {
    let path = binary_path.to_string_lossy();
    match shell {
        HookCommandShell::Posix => {
            let quoted = format!("'{}'", path.replace('\'', "'\\''"));
            format!("if [ -x {quoted} ]; then {quoted} {subcommand}; fi")
        }
        HookCommandShell::Windows => {
            // The CLI already runs hook commands through the Windows host shell.
            // Starting another cmd.exe here makes the hook consume Claude's JSON
            // stdin as shell input instead of forwarding it to the executable.
            format!(r#"if exist "{path}" "{path}" {subcommand}"#)
        }
    }
}

pub(crate) fn is_guarded_hook_command(command: &str) -> bool {
    let command = command.trim_start();
    command.starts_with("if [ -x ") || command.starts_with("if exist ")
}

#[cfg(test)]
#[path = "hook_command_tests.rs"]
mod tests;
