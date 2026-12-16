//! Shell 集成脚本注入（OSC 133 命令边界 + OSC 7 cwd）。
//!
//! 仅对**纯 shell 标签页**（cli_tool == none）生效：让 shell 主动发出
//! `OSC 133;C;<cmd>`（命令开始，osc_state_detect 据此识别 agent 启动）和
//! `OSC 133;D;<exit>`（命令结束 + 退出码），宿主无需解析 prompt 文本。
//! launch_task 直启的 CLI 会话没有 shell，状态信号走 hook 的 OSC 777 通道。
//!
//! 注入方式（参考 Terax pty/scripts/）：
//! - pwsh / powershell：`-NoExit -File <script>`，脚本包装用户 prompt 函数，
//!   每次出 prompt 时发 D + OSC 7（PowerShell 无原生 preexec，不发 C——
//!   检测器的武装来自 OSC 777，D 仍能携带 agent 退出码）
//! - bash / git-bash：`--rcfile <script>`，脚本先 source ~/.bashrc，
//!   DEBUG trap 发 C（ip 门控防 PROMPT_COMMAND 误触发），PROMPT_COMMAND 发 D
//! - zsh：`ZDOTDIR=<dir>`，转发用户 dotfiles 后挂 preexec/precmd 钩子
//! - cmd / fish / wsl：不注入（透传）
//!
//! 脚本每次启动覆盖写入 `<data_dir>/shell-integration/`，写失败不阻断启动。

use std::collections::HashMap;
use std::path::Path;
use tracing::warn;

const PWSH_SCRIPT: &str = r#"# CC-Panes shell integration: OSC 133;D (exit code) + OSC 7 (cwd).
# Overwritten by CC-Panes on every launch - do not edit.
if ($null -eq $global:__ccpanes_prompt) {
  $global:__ccpanes_prompt = $function:prompt
  function global:prompt {
    $__ec = if ($global:LASTEXITCODE -is [int]) { $global:LASTEXITCODE } elseif ($?) { 0 } else { 1 }
    $__e = [char]27
    $__p = ($executionContext.SessionState.Path.CurrentLocation.ProviderPath) -replace '\\', '/'
    [Console]::Write("$__e]133;D;$__ec$__e\$__e]7;file://$env:COMPUTERNAME/$__p$__e\")
    & $global:__ccpanes_prompt
  }
}
"#;

const BASH_SCRIPT: &str = r#"# CC-Panes shell integration (bash): OSC 133;C/D + OSC 7.
# Overwritten by CC-Panes on every launch - do not edit.
[ -f "$HOME/.bashrc" ] && source "$HOME/.bashrc"

__ccpanes_ip=1
__ccpanes_ec=0
__ccpanes_preexec() {
  [ "$__ccpanes_ip" = 1 ] || return
  __ccpanes_ip=0
  printf '\033]133;C;%s\033\\' "$BASH_COMMAND"
}
__ccpanes_save_ec() { __ccpanes_ec=$?; }
__ccpanes_precmd() {
  printf '\033]133;D;%s\033\\\033]7;file://%s%s\033\\' "$__ccpanes_ec" "${HOSTNAME:-localhost}" "$PWD"
  __ccpanes_ip=1
}
trap '__ccpanes_preexec' DEBUG
PROMPT_COMMAND="__ccpanes_save_ec${PROMPT_COMMAND:+;$PROMPT_COMMAND};__ccpanes_precmd"
"#;

// 用户 dotfiles 目录若指回 CC-Panes 自己的集成目录（宿主进程本身就是从 CC-Panes 终端里
// 启动的，比如在终端里跑 `tauri dev`），转发就会自己 source 自己，zsh 报
// "job table full or recursion limit exceeded"。Rust 侧已过滤，这里再兜一层：
// 指回当前集成目录时改用 $HOME；同一 shell 里重入直接跳过。
const ZSHENV_SCRIPT: &str = r#"# CC-Panes shell integration bootstrap (zsh). Do not edit.
if [ -z "$__CCPANES_IN_ZSHENV" ]; then
  __CCPANES_IN_ZSHENV=1
  export __CCPANES_USER_ZDOTDIR="${__CCPANES_USER_ZDOTDIR:-$HOME}"
  [ "$__CCPANES_USER_ZDOTDIR" = "$ZDOTDIR" ] && export __CCPANES_USER_ZDOTDIR="$HOME"
  [ -f "$__CCPANES_USER_ZDOTDIR/.zshenv" ] && source "$__CCPANES_USER_ZDOTDIR/.zshenv"
  unset __CCPANES_IN_ZSHENV
fi
"#;

const ZPROFILE_SCRIPT: &str = r#"# CC-Panes shell integration (zsh). Do not edit.
if [ -z "$__CCPANES_IN_ZPROFILE" ]; then
  __CCPANES_IN_ZPROFILE=1
  [ -f "$__CCPANES_USER_ZDOTDIR/.zprofile" ] && source "$__CCPANES_USER_ZDOTDIR/.zprofile"
  unset __CCPANES_IN_ZPROFILE
fi
"#;

const ZLOGIN_SCRIPT: &str = r#"# CC-Panes shell integration (zsh). Do not edit.
if [ -z "$__CCPANES_IN_ZLOGIN" ]; then
  __CCPANES_IN_ZLOGIN=1
  [ -f "$__CCPANES_USER_ZDOTDIR/.zlogin" ] && source "$__CCPANES_USER_ZDOTDIR/.zlogin"
  unset __CCPANES_IN_ZLOGIN
fi
"#;

const ZSHRC_SCRIPT: &str = r#"# CC-Panes shell integration (zsh): OSC 133;C/D + OSC 7. Do not edit.
if [ -z "$__CCPANES_IN_ZSHRC" ]; then
  __CCPANES_IN_ZSHRC=1
  [ -f "$__CCPANES_USER_ZDOTDIR/.zshrc" ] && source "$__CCPANES_USER_ZDOTDIR/.zshrc"
  unset __CCPANES_IN_ZSHRC
fi

autoload -Uz add-zsh-hook
__ccpanes_preexec() { printf '\033]133;C;%s\033\\' "$1" }
__ccpanes_precmd() {
  local __ec=$?
  printf '\033]133;D;%s\033\\\033]7;file://%s%s\033\\' "$__ec" "${HOST:-localhost}" "$PWD"
}
add-zsh-hook precmd __ccpanes_precmd
add-zsh-hook preexec __ccpanes_preexec
"#;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ShellKind {
    Pwsh,
    Bash,
    Zsh,
}

fn classify(command: &str) -> Option<ShellKind> {
    let base = Path::new(command)
        .file_name()
        .map(|n| n.to_string_lossy().to_ascii_lowercase())?;
    let base = base.strip_suffix(".exe").unwrap_or(&base);
    match base {
        "pwsh" | "powershell" => Some(ShellKind::Pwsh),
        "bash" => Some(ShellKind::Bash),
        "zsh" => Some(ShellKind::Zsh),
        _ => None,
    }
}

/// 对纯 shell 标签页应用集成脚本。失败时透传原始命令（不阻断启动）。
///
/// 返回 (command, args)；zsh 通过 `env` 注入 ZDOTDIR。
pub(super) fn apply(
    data_dir: &Path,
    command: String,
    mut args: Vec<String>,
    env: &mut HashMap<String, String>,
) -> (String, Vec<String>) {
    let Some(kind) = classify(&command) else {
        return (command, args);
    };

    let dir = data_dir.join("shell-integration");
    match write_scripts(&dir, kind) {
        Ok(()) => {}
        Err(e) => {
            warn!("shell integration scripts write failed (non-fatal): {e}");
            return (command, args);
        }
    }

    match kind {
        ShellKind::Pwsh => {
            args.extend([
                "-NoExit".to_string(),
                "-File".to_string(),
                dir.join("integration.ps1").to_string_lossy().to_string(),
            ]);
        }
        ShellKind::Bash => {
            args.extend([
                "--rcfile".to_string(),
                script_path_for_bash(&dir.join("bashrc.bash")),
            ]);
        }
        ShellKind::Zsh => {
            // 保留用户原 ZDOTDIR，脚本据此转发 dotfiles。宿主进程若是从 CC-Panes 终端里
            // 启动的（dev 版跑在正式版的终端里最常见），它继承到的 ZDOTDIR 是集成目录本身，
            // 不能当成用户的；总是显式写入，盖掉继承来的旧值（空串 = 脚本回落 $HOME）。
            let user_zdotdir = resolve_user_zdotdir(
                std::env::var("ZDOTDIR").ok(),
                std::env::var("__CCPANES_USER_ZDOTDIR").ok(),
            );
            env.insert(
                "__CCPANES_USER_ZDOTDIR".to_string(),
                user_zdotdir.unwrap_or_default(),
            );
            env.insert(
                "ZDOTDIR".to_string(),
                dir.join("zsh").to_string_lossy().to_string(),
            );
        }
    }
    (command, args)
}

/// 选出用户真正的 zsh dotfiles 目录：当前 ZDOTDIR 优先；它是 CC-Panes 集成目录时，
/// 退到上一层集成记下的原值；都不可用返回 None（脚本回落 `$HOME`）。
fn resolve_user_zdotdir(zdotdir: Option<String>, saved: Option<String>) -> Option<String> {
    [zdotdir, saved]
        .into_iter()
        .flatten()
        .find(|dir| !dir.trim().is_empty() && !is_ccpanes_zdotdir(Path::new(dir)))
}

/// 任意数据目录（正式版 / dev 版）下的 `shell-integration/zsh`，或 `.zshenv` 带集成标记的目录。
fn is_ccpanes_zdotdir(dir: &Path) -> bool {
    let mut parts = dir.components().rev().filter_map(|c| match c {
        std::path::Component::Normal(name) => Some(name.to_string_lossy().to_string()),
        _ => None,
    });
    if parts.next().as_deref() == Some("zsh")
        && parts.next().as_deref() == Some("shell-integration")
    {
        return true;
    }
    std::fs::read_to_string(dir.join(".zshenv"))
        .map(|content| content.starts_with("# CC-Panes shell integration"))
        .unwrap_or(false)
}

/// git-bash 接受 Windows 路径但正斜杠形式更稳（`D:/...`）。
fn script_path_for_bash(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

fn write_scripts(dir: &Path, kind: ShellKind) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    match kind {
        ShellKind::Pwsh => {
            write_if_changed(&dir.join("integration.ps1"), PWSH_SCRIPT)?;
        }
        ShellKind::Bash => {
            write_if_changed(&dir.join("bashrc.bash"), BASH_SCRIPT)?;
        }
        ShellKind::Zsh => {
            let zdir = dir.join("zsh");
            std::fs::create_dir_all(&zdir)?;
            write_if_changed(&zdir.join(".zshenv"), ZSHENV_SCRIPT)?;
            write_if_changed(&zdir.join(".zprofile"), ZPROFILE_SCRIPT)?;
            write_if_changed(&zdir.join(".zlogin"), ZLOGIN_SCRIPT)?;
            write_if_changed(&zdir.join(".zshrc"), ZSHRC_SCRIPT)?;
        }
    }
    Ok(())
}

/// 内容一致时跳过写入，避免多标签页并发启动时互相覆盖同一文件。
fn write_if_changed(path: &Path, content: &str) -> std::io::Result<()> {
    if let Ok(existing) = std::fs::read_to_string(path) {
        if existing == content {
            return Ok(());
        }
    }
    std::fs::write(path, content)
}

#[cfg(test)]
#[path = "shell_integration_tests.rs"]
mod tests;
