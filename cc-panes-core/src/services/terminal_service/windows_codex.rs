use crate::models::CliTool;
use std::path::Path;
use std::path::PathBuf;

fn requires_wrapper(cwd: &Path) -> bool {
    !cwd.as_os_str().to_string_lossy().is_ascii()
}

/// 是否需要给 Codex 做非 ASCII cwd 直启改写（`-C` 方案）。
///
/// 三个条件缺一不可：**本地**启动、CLI 是 Codex、cwd 含非 ASCII 字符。
/// WSL/SSH 模式的 cwd 同样取项目的 Windows 路径（三分支同构），不能把它们
/// 的 `wsl.exe` argv 加 `-C`。
pub(super) fn should_bootstrap(is_local_launch: bool, cli_tool: CliTool, cwd: &Path) -> bool {
    is_local_launch && cli_tool == CliTool::Codex && requires_wrapper(cwd)
}

/// 非 ASCII cwd 的 codex 直启改写：ConPTY 根进程 = codex.exe，spawn cwd 落 ASCII
/// 目录（绕开「codex.exe 直接作 ConPTY 根进程 + 非 ASCII cwd 零输出」的原始
/// bug），codex 用 `-C <原 cwd>` 自己 cd 进中文项目目录。
///
/// 为什么不再包 cmd/powershell shim：任何包装进程插在 codex.exe 与 ConPTY 之间
/// 都会破坏输入链路（活体实锤：shim 会话 banner 能渲染、composer 不回显任何
/// 按键；直启 + `-C` 探针回显正常）。
pub(super) fn rewrite_with_cd_arg(mut args: Vec<String>, cwd: &Path) -> (PathBuf, Vec<String>) {
    let spawn_cwd = ascii_spawn_cwd();
    let mut rewritten = Vec::with_capacity(args.len() + 2);
    rewritten.push("-C".to_string());
    rewritten.push(cwd.as_os_str().to_string_lossy().into_owned());
    rewritten.append(&mut args);
    (spawn_cwd, rewritten)
}

/// `-C` 直启的 spawn cwd：必须 ASCII，优先 %TEMP%，兜底系统 Temp。
fn ascii_spawn_cwd() -> PathBuf {
    let temp = std::env::temp_dir();
    if temp.as_os_str().to_string_lossy().is_ascii() {
        temp
    } else {
        PathBuf::from(r"C:\Windows\Temp")
    }
}

#[cfg(test)]
#[path = "windows_codex_tests.rs"]
mod tests;
