//! 启动 prompt 的投递方式（docs/121 1.14）：长 prompt 落文件、多行 prompt 等终端就绪后粘贴。
use super::*;

/// 长 prompt 阈值（字节）。超过此长度的 prompt 将被写入文件，用短引用替代。
/// 8KB 足以避免 Windows 命令行长度限制和 ConPTY/ink 处理异常。
const PROMPT_FILE_THRESHOLD: usize = 8192;

pub(super) const PASTE_READY_WAIT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

const PASTE_READY_POLL_INTERVAL: std::time::Duration = std::time::Duration::from_millis(50);

pub(super) const CREATE_LAUNCH_DEADLINE: std::time::Duration = std::time::Duration::from_secs(50);

pub(super) struct LaunchPromptDelivery {
    pub(super) initial_prompt: Option<String>,
    pub(super) deferred_prompt: Option<String>,
}

pub(super) fn prepare_launch_prompt(
    project_path: &str,
    task_id: &str,
    prompt: Option<String>,
    backend_kind: TerminalBackendKind,
) -> LaunchPromptDelivery {
    let Some(prompt) = prompt else {
        return LaunchPromptDelivery {
            initial_prompt: None,
            deferred_prompt: None,
        };
    };

    let can_defer = backend_kind == TerminalBackendKind::InProcess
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

/// 将长 prompt 写入 `.ccpanes/.cache/prompts/<id>.md`（docs/98），返回文件路径
fn write_prompt_file(project_path: &str, id: &str, prompt: &str) -> std::io::Result<PathBuf> {
    let dir = cc_panes_core::utils::project_dirs::ensure_cache_subdir(
        std::path::Path::new(project_path),
        "prompts",
    )?;
    let file_path = dir.join(format!("{}.md", id));
    std::fs::write(&file_path, prompt)?;
    Ok(file_path)
}

/// 如果 prompt 超过阈值，写入文件并返回短引用指令；否则原样返回。
/// 这是防止长 prompt 导致终端黑屏的安全网。
pub(super) fn externalize_long_prompt(project_path: &str, id: &str, prompt: String) -> String {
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

pub(super) async fn wait_for_paste_ready(
    terminal_backend: Arc<TerminalBackendState>,
    session_id: &str,
    timeout: std::time::Duration,
) -> std::result::Result<bool, String> {
    let started_at = std::time::Instant::now();
    loop {
        let sid = session_id.to_string();
        let ready = backend_call_for_state(terminal_backend.clone(), move |backend| {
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
mod tests {
    use super::*;

    #[test]
    fn launch_prompt_selection_defers_only_in_process_multiline_text() {
        let multiline = prepare_launch_prompt(
            "/tmp/project",
            "task",
            Some("first\nsecond".to_string()),
            TerminalBackendKind::InProcess,
        );
        assert_eq!(multiline.initial_prompt, None);
        assert_eq!(multiline.deferred_prompt.as_deref(), Some("first\nsecond"));

        let single_line = prepare_launch_prompt(
            "/tmp/project",
            "task",
            Some("single line".to_string()),
            TerminalBackendKind::InProcess,
        );
        assert_eq!(single_line.initial_prompt.as_deref(), Some("single line"));
        assert_eq!(single_line.deferred_prompt, None);

        let daemon = prepare_launch_prompt(
            "/tmp/project",
            "task",
            Some("first\nsecond".to_string()),
            TerminalBackendKind::Daemon,
        );
        assert_eq!(daemon.initial_prompt.as_deref(), Some("first\nsecond"));
        assert_eq!(daemon.deferred_prompt, None);
    }

    #[test]
    fn launch_prompt_selection_keeps_long_prompt_externalization() {
        let project = tempfile::tempdir().expect("create project dir");
        let prompt = format!("first line\n{}", "x".repeat(PROMPT_FILE_THRESHOLD));

        let delivery = prepare_launch_prompt(
            project.path().to_str().expect("project path"),
            "long-task",
            Some(prompt.clone()),
            TerminalBackendKind::InProcess,
        );

        assert_eq!(delivery.deferred_prompt, None);
        assert!(delivery
            .initial_prompt
            .as_deref()
            .is_some_and(|text| text.starts_with("Read the detailed task description")));
        let prompt_file = project
            .path()
            .join(".ccpanes")
            .join(".cache")
            .join("prompts")
            .join("long-task.md");
        assert_eq!(std::fs::read_to_string(prompt_file).unwrap(), prompt);
    }
}
