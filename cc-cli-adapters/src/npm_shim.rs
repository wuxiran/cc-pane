//! Windows npm `.cmd`/`.bat` shim 改写

#[cfg(any(windows, test))]
use crate::executable::{executable_extensions, find_executable_in_dirs, fresh_environment_dirs};
#[cfg(any(windows, test))]
use std::path::{Path, PathBuf};

/// 判断路径是否为 Windows 批处理 shim（`.cmd`/`.bat`）。
#[cfg(any(windows, test))]
fn is_windows_batch_file(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| {
            let ext = ext.to_ascii_lowercase();
            ext == "cmd" || ext == "bat"
        })
        .unwrap_or(false)
}

/// 判断 shim 入口是否为 Windows PE 原生二进制（`.exe`）。这类入口必须直接
/// 运行，不能作为脚本传给 `node`。
#[cfg(any(windows, test))]
fn is_pe_binary(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.eq_ignore_ascii_case("exe"))
        .unwrap_or(false)
}

/// 为 npm shim 寻找 `node` 可执行文件：优先 shim 同目录的 `node.exe`，其次进程 PATH，
/// 最后重读一次机器当前环境。
#[cfg(any(windows, test))]
fn node_for_npm_shim(shim_path: &Path) -> Option<PathBuf> {
    if let Some(dir) = shim_path.parent() {
        let adjacent_node = dir.join("node.exe");
        if adjacent_node.is_file() {
            return Some(adjacent_node);
        }
    }
    if let Ok(node) = which::which("node") {
        return Some(node);
    }
    // `which` 只看进程 PATH，而常驻 daemon 的那份是启动快照：nvm-windows / volta 装的
    // node 在 daemon 起跑之后才出现时这里必然落空，接着掉到 cmd.exe 兜底——而那条路里
    // 的 shim 自己还是要靠 PATH 找 node，等于换个地方失败。所以同样走一次环境自愈。
    let fresh_dirs = fresh_environment_dirs();
    find_executable_in_dirs("node", &fresh_dirs, &executable_extensions())
}

/// 从 npm 生成的 `.cmd` shim 内容中解析真正的 JS 入口绝对路径。
///
/// npm shim 末行形如：
/// ```text
/// ... "%_prog%"  "%dp0%\node_modules\opencode-ai\bin\opencode" %*
/// ```
/// 这里提取 `%dp0%` 之后的相对路径，并用 shim 所在目录替换 `%dp0%`。
#[cfg(any(windows, test))]
fn parse_npm_shim_entry(shim_path: &Path) -> Option<PathBuf> {
    let dir = shim_path.parent()?;
    let contents = std::fs::read_to_string(shim_path).ok()?;

    for line in contents.lines() {
        // 只看真正的执行行（含 `%*` 透传参数），跳过 `IF EXIST "%dp0%\node.exe"`
        // 之类的探测行，避免误把 node.exe 当成入口。
        if !line.contains("%dp0%") || !line.contains("%*") {
            continue;
        }
        // 取该行里以 `%dp0%` 开头、由引号包裹的 token。
        let mut search = line;
        while let Some(start) = search.find("\"%dp0%") {
            let after_quote = &search[start + 1..]; // 跳过起始引号
            if let Some(end) = after_quote.find('"') {
                let token = &after_quote[..end]; // 形如 %dp0%\node_modules\...\opencode
                let rel = token
                    .trim_start_matches("%dp0%")
                    .trim_start_matches(['\\', '/']);
                if !rel.is_empty() {
                    // shim 内是 Windows 反斜杠分隔，按 `\` 和 `/` 拆分后逐段 join，
                    // 让路径在任意平台都能正确拼接（便于跨平台单测）。
                    let mut entry = dir.to_path_buf();
                    for segment in rel.split(['\\', '/']).filter(|s| !s.is_empty()) {
                        entry.push(segment);
                    }
                    if entry.is_file() {
                        return Some(entry);
                    }
                    // npm shim 的入口 token 常省略扩展名（如 `...\bin\opencode`）。
                    // 若同名 `.exe` 存在，说明该 CLI 分发的是原生 PE 二进制
                    // （opencode 等），返回该 `.exe` 供上层直接运行。
                    let exe_entry = entry.with_extension("exe");
                    if exe_entry.is_file() {
                        return Some(exe_entry);
                    }
                }
                search = &after_quote[end + 1..];
            } else {
                break;
            }
        }
    }
    None
}

/// 在 Windows 上把 npm `.cmd`/`.bat` shim 改写为可被 PTY 直接启动的命令。
///
/// - 非 Windows 或非批处理文件：原样透传。
/// - 批处理文件：
///   - 入口是 PE 原生二进制（`.exe`，如 opencode）：直接运行该 `.exe`，不经 node。
///   - 入口是 JS 脚本：解析出 `node <entry>` 直接启动。
///   - 解析失败：回退到 `cmd.exe /c <shim> <args>`（至少能拉起，优于直接失败）。
#[cfg(windows)]
pub fn rewrite_windows_npm_shim(command: String, args: Vec<String>) -> (String, Vec<String>) {
    let path = PathBuf::from(&command);
    if !is_windows_batch_file(&path) {
        return (command, args);
    }

    if let Some(entry) = parse_npm_shim_entry(&path) {
        // 入口是 PE 二进制：PTY 可直接 CreateProcess 拉起，绝不能交给 node。
        if is_pe_binary(&entry) {
            let effective_command = entry.to_string_lossy().into_owned();
            tracing::info!(
                shim = %command,
                final_command = %effective_command,
                launch_kind = "native_exe",
                arg_count = args.len(),
                "windows npm shim: using native executable entry"
            );
            return (effective_command, args);
        }
        // 入口是 JS 脚本：用 node 运行。
        if let Some(node) = node_for_npm_shim(&path) {
            let effective_command = node.to_string_lossy().into_owned();
            let mut effective_args = vec![entry.to_string_lossy().into_owned()];
            effective_args.extend(args);
            tracing::info!(
                shim = %command,
                final_command = %effective_command,
                entry = %entry.display(),
                launch_kind = "node_entry",
                arg_count = effective_args.len(),
                "windows npm shim: using node entry"
            );
            return (effective_command, effective_args);
        }
    }

    tracing::warn!(
        command = %command,
        final_command = "cmd.exe",
        launch_kind = "cmd_fallback",
        arg_count = args.len(),
        "windows npm shim: node/entry 解析失败，回退到 cmd.exe /c"
    );
    let mut effective_args = vec!["/c".to_string(), command];
    effective_args.extend(args);
    ("cmd.exe".to_string(), effective_args)
}

/// 非 Windows 平台：原样透传。
#[cfg(not(windows))]
pub fn rewrite_windows_npm_shim(command: String, args: Vec<String>) -> (String, Vec<String>) {
    (command, args)
}

#[cfg(test)]
#[path = "npm_shim_tests.rs"]
mod tests;
