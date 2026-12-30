//! 启动 prompt 的投递方式（docs/121 1.14）：长 prompt 落文件、多行 prompt 等终端就绪后粘贴。
use super::*;

/// 长 prompt 阈值（字节）。超过此长度的 prompt 将被写入文件，用短引用替代。
/// 8KB 足以避免 Windows 命令行长度限制和 ConPTY/ink 处理异常。
const PROMPT_FILE_THRESHOLD: usize = 8192;

pub const PASTE_READY_WAIT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

const PASTE_READY_POLL_INTERVAL: std::time::Duration = std::time::Duration::from_millis(50);

pub const CREATE_LAUNCH_DEADLINE: std::time::Duration = std::time::Duration::from_secs(50);

pub struct LaunchPromptDelivery {
    pub initial_prompt: Option<String>,
    pub deferred_prompt: Option<String>,
}

pub fn prepare_launch_prompt(
    project_path: &str,
    task_id: &str,
    prompt: Option<String>,
    backend_kind: TerminalBackendKind,
    requires_launch_arg: bool,
) -> LaunchPromptDelivery {
    let Some(prompt) = prompt else {
        return LaunchPromptDelivery {
            initial_prompt: None,
            deferred_prompt: None,
        };
    };

    let can_defer = !requires_launch_arg
        && backend_kind == TerminalBackendKind::InProcess
        && prompt.len() <= PROMPT_FILE_THRESHOLD
        && prompt.contains('\n');
    if can_defer {
        return LaunchPromptDelivery {
            initial_prompt: None,
            deferred_prompt: Some(prompt),
        };
    }

    // In daemon mode the PTY reader and paste_ready flag live in the daemon process,
    // while launch_task runs in Tauri. Until the flag is bridged, preserve the positional
    // prompt path instead of waiting ten seconds on an unreadable readiness signal.
    LaunchPromptDelivery {
        initial_prompt: Some(externalize_long_prompt(project_path, task_id, prompt)),
        deferred_prompt: None,
    }
}

/// 将长 prompt 写入 `.ccpanes/.cache/prompts/<id>.md`（docs/98），返回文件路径。
///
/// 刻意留在项目里：CLI 按路径读它，而 CLI 可能跑在 WSL / SSH 主机 / 只放行项目目录的沙箱里，
/// 看不到 CC-Panes 的数据目录。每次写入顺带清掉超过 7 天的旧 prompt，目录不会越积越多。
fn write_prompt_file(project_path: &str, id: &str, prompt: &str) -> std::io::Result<PathBuf> {
    let dir = crate::utils::project_dirs::ensure_project_resident_subdir(
        std::path::Path::new(project_path),
        "prompts",
    )?;
    crate::utils::project_dirs::prune_stale_files(&dir, crate::utils::project_dirs::PROMPT_MAX_AGE);
    let file_path = dir.join(format!("{}.md", id));
    std::fs::write(&file_path, prompt)?;
    Ok(file_path)
}

/// 如果 prompt 超过阈值，写入文件并返回短引用指令；否则原样返回。
/// 这是防止长 prompt 导致终端黑屏的安全网。
pub fn externalize_long_prompt(project_path: &str, id: &str, prompt: String) -> String {
    if prompt.len() <= PROMPT_FILE_THRESHOLD {
        return prompt;
    }
    match write_prompt_file(project_path, id, &prompt) {
        Ok(path) => {
            info!(
                path = %path.display(),
                len = prompt.len(),
                "Long prompt externalized to file"
            );
            format!(
                "Read the detailed task description from '{}' and execute it. \
                 After reading, delete the file.",
                path.display()
            )
        }
        Err(e) => {
            warn!(err = %e, "Failed to write prompt file, using original");
            prompt
        }
    }
}

pub async fn wait_for_paste_ready(
    sessions: &dyn LaunchSessionBackend,
    session_id: &str,
    timeout: std::time::Duration,
) -> std::result::Result<bool, String> {
    let started_at = std::time::Instant::now();
    loop {
        let sid = session_id.to_string();
        let ready = blocking_backend_call(sessions.backend(), move |backend| {
            backend.is_paste_ready(&sid)
        })
        .await?;
        if ready {
            return Ok(true);
        }

        let elapsed = started_at.elapsed();
        if elapsed >= timeout {
            return Ok(false);
        }
        tokio::time::sleep(std::cmp::min(
            PASTE_READY_POLL_INTERVAL,
            timeout.saturating_sub(elapsed),
        ))
        .await;
    }
}

#[cfg(test)]
#[path = "prompt_tests.rs"]
mod tests;
