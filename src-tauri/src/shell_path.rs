//! macOS / Linux：GUI 进程拿不到登录 shell 的 PATH，启动时从缓存或常见目录补齐。

use std::sync::Arc;

/// Strip ANSI escape sequences from a string.
/// Handles CSI sequences like `\x1b[31m`, `\x1b[0m`, etc.
#[cfg(not(target_os = "windows"))]
fn strip_ansi_escapes(s: &str) -> String {
    let mut result = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            // consume '[' if present
            if let Some(next) = chars.next() {
                if next == '[' {
                    // consume until a letter (the terminator)
                    for sc in chars.by_ref() {
                        if sc.is_ascii_alphabetic() {
                            break;
                        }
                    }
                }
                // else: lone ESC + non-'[', skip both
            }
        } else {
            result.push(c);
        }
    }
    result
}

#[cfg(not(target_os = "windows"))]
fn append_sanitized_path_entry(dirs: &mut Vec<String>, entry: &str) {
    let trimmed = entry.trim();
    if trimmed.is_empty() || trimmed.contains("Restored session") {
        return;
    }

    let path = std::path::Path::new(trimmed);
    if !path.is_absolute() || !path.is_dir() {
        return;
    }

    if !dirs.iter().any(|existing| existing == trimmed) {
        dirs.push(trimmed.to_string());
    }
}

#[cfg(not(target_os = "windows"))]
fn recover_path_entry_from_noisy_segment(segment: &str) -> Option<&str> {
    let direct = segment.trim();
    if std::path::Path::new(direct).is_absolute() {
        return Some(direct);
    }

    direct
        .split_whitespace()
        .rev()
        .find(|token| std::path::Path::new(token).is_absolute())
}

/// Normalize shell/cache PATH output before it becomes process state.
///
/// Login shells can print status text to stdout (for example "Restored session: ...")
/// before `echo $PATH`; keep only existing absolute directories and de-duplicate them.
#[cfg(not(target_os = "windows"))]
pub(crate) fn sanitize_path_output(raw: &str) -> Option<String> {
    let stripped = strip_ansi_escapes(raw);
    let mut dirs: Vec<String> = Vec::new();

    for line in stripped.lines() {
        for segment in line.split(':') {
            if let Some(entry) = recover_path_entry_from_noisy_segment(segment) {
                append_sanitized_path_entry(&mut dirs, entry);
            }
        }
    }

    if dirs.is_empty() {
        None
    } else {
        Some(dirs.join(":"))
    }
}

/// 获取 PATH 缓存文件路径
#[cfg(not(target_os = "windows"))]
pub(crate) fn get_path_cache_file() -> String {
    let home = dirs::home_dir().unwrap_or_else(|| std::path::PathBuf::from("."));
    home.join(crate::utils::APP_DIR_NAME)
        .join("cached_path")
        .to_string_lossy()
        .to_string()
}

/// 写 PATH 缓存文件（确保父目录存在）
#[cfg(not(target_os = "windows"))]
fn write_path_cache(file: &str, path: &str) -> std::io::Result<()> {
    let p = std::path::Path::new(file);
    if let Some(parent) = p.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let path = sanitize_path_output(path).ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "PATH has no valid entries",
        )
    })?;
    std::fs::write(file, path)
}

/// 从 shell 解析 PATH（10 秒超时）
#[cfg(not(target_os = "windows"))]
fn resolve_path_from_shell(shell: &str) -> Option<String> {
    let child = std::process::Command::new(shell)
        .args(["-ilc", "echo $PATH"])
        .env("CCPANES_RESOLVING_ENVIRONMENT", "1")
        .env("ZSH_TMUX_AUTOSTART", "false")
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .ok()?;

    let child_pid = child.id();
    let (tx, rx) = std::sync::mpsc::channel();
    let child = Arc::new(std::sync::Mutex::new(Some(child)));
    let worker_child = child.clone();
    if let Err(error) = cc_panes_core::pty::thread::spawn_named("cc-panes-shell-env", move || {
        if let Some(child) = worker_child
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        {
            let _ = tx.send(child.wait_with_output());
        }
    }) {
        eprintln!("[boot] shell environment reader unavailable: {error}");
        if let Some(mut child) = child.lock().unwrap_or_else(|e| e.into_inner()).take() {
            if let Err(error) = child.kill() {
                eprintln!("[boot] shell kill failed: {error}");
            }
            if let Err(error) = child.wait() {
                eprintln!("[boot] shell reap failed: {error}");
            }
        }
        return None;
    }

    match rx.recv_timeout(std::time::Duration::from_secs(10)) {
        Ok(Ok(output)) if output.status.success() => {
            let raw = String::from_utf8_lossy(&output.stdout);
            sanitize_path_output(&raw)
        }
        _ => {
            eprintln!("[boot] shell timed out or failed, killing pid={child_pid}");
            #[cfg(unix)]
            unsafe {
                libc::kill(child_pid as i32, libc::SIGKILL);
            }
            None
        }
    }
}

/// well-known paths fallback：扫描常见目录，存在才加入
#[cfg(not(target_os = "windows"))]
fn build_fallback_path() -> String {
    let home = dirs::home_dir().unwrap_or_else(|| std::path::PathBuf::from("/tmp"));
    let home_str = home.to_string_lossy();

    let mut dirs: Vec<String> = Vec::new();

    // 用户级工具目录
    let user_dirs = [
        format!("{home_str}/.cargo/bin"),
        format!("{home_str}/.local/bin"),
    ];
    for d in &user_dirs {
        append_sanitized_path_entry(&mut dirs, d);
    }

    // nvm：找最新的 node 版本目录（semver 感知，字典序会把 v9 挑赢 v20）
    let nvm_dir = std::env::var("NVM_DIR").unwrap_or_else(|_| format!("{home_str}/.nvm"));
    let nvm_versions = std::path::Path::new(&nvm_dir).join("versions/node");
    if let Some(bin) = cc_cli_adapters::nvm_node_bin_dirs(&nvm_versions).first() {
        append_sanitized_path_entry(&mut dirs, &bin.to_string_lossy());
    }

    // shell 配置才进 PATH 的包管理器目录（bun/pnpm/volta/asdf/fnm）
    for d in cc_cli_adapters::extra_unix_tool_dirs(&home) {
        append_sanitized_path_entry(&mut dirs, &d.to_string_lossy());
    }

    // 系统级目录
    let system_dirs = [
        "/opt/homebrew/bin",
        "/opt/homebrew/sbin",
        "/usr/local/bin",
        "/usr/local/sbin",
        "/usr/bin",
        "/bin",
        "/usr/sbin",
        "/sbin",
        "/opt/local/bin",
    ];
    for d in &system_dirs {
        append_sanitized_path_entry(&mut dirs, d);
    }

    // 追加当前 PATH 去重
    if let Ok(current) = std::env::var("PATH") {
        for entry in current.split(':') {
            append_sanitized_path_entry(&mut dirs, entry);
        }
    }

    dirs.join(":")
}

/// 后台刷新 PATH 缓存 + 更新当前进程 PATH
#[cfg(not(target_os = "windows"))]
fn refresh_path_cache(cache_file: &str) {
    // $SHELL 缺失时按平台回落（macOS → /bin/zsh，回落 /bin/sh 的话
    // `-ilc` 不读 zsh 配置，抓出来的 PATH 还是残缺的）
    let shell = cc_cli_adapters::resolve_login_shell();
    if let Some(path) = resolve_path_from_shell(&shell) {
        let _ = write_path_cache(cache_file, &path);
        unsafe {
            std::env::set_var("PATH", &path);
        }
        eprintln!(
            "[boot/bg] PATH cache refreshed + process PATH updated ({} entries)",
            path.split(':').count()
        );
    }
}

/// 两层 PATH 加载：缓存 → well-known fallback（shell 全走后台）
#[cfg(not(target_os = "windows"))]
pub(crate) fn load_full_path() {
    let cache_file = get_path_cache_file();

    // 1. 尝试读缓存
    if let Ok(cached) = std::fs::read_to_string(&cache_file) {
        if let Some(cached) = sanitize_path_output(&cached) {
            let _ = write_path_cache(&cache_file, &cached);
            eprintln!(
                "[boot] PATH loaded from cache ({} entries)",
                cached.split(':').count()
            );
            unsafe {
                std::env::set_var("PATH", &cached);
            }
            let cache_file_bg = cache_file.clone();
            cc_panes_core::pty::thread::spawn_optional("cc-panes-path-refresh", move || {
                refresh_path_cache(&cache_file_bg)
            });
            return;
        }
    }

    // 2. 无缓存：立即用 well-known paths（纯 fs 扫描，<1ms）
    let path = build_fallback_path();
    eprintln!(
        "[boot] PATH set from well-known paths ({} entries), shell refresh in background",
        path.split(':').count()
    );
    unsafe {
        std::env::set_var("PATH", &path);
    }

    // 后台 spawn shell 刷新缓存 + 更新当前进程 PATH
    cc_panes_core::pty::thread::spawn_optional("cc-panes-path-refresh", move || {
        refresh_path_cache(&cache_file)
    });
}
