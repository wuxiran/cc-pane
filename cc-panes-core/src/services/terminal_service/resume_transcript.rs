//! 本机 Claude resume 前的 transcript 对齐。
//!
//! Claude 只在它自己的配置目录（`CLAUDE_CONFIG_DIR`，没设则 `~/.claude`）里按 id 找会话。
//! 会话若是另一个启动器建的（各用各的配置目录），换启动器之后
//! 直接 `--resume` 就报 `No conversation found`，前端随即把 resume id 当死 id 撤掉——对话
//! 其实还在磁盘上。启动前把最新的 transcript 复制进这次真正会读的目录，就能接上。
//!
//! 自定义启动程序可能在内部换掉配置目录，外面看不出它读哪里，复制也就没有可靠的目标。
//! 这时改为把 transcript 的完整路径交给 `--resume`：Claude 直接打开并继续写同一个文件，
//! 会话 id 不变，来回切换启动程序也不会分叉成几份。

use super::*;
use crate::services::claude_account_migration::{
    ensure_resume_transcript, lookup_projects_roots, newest_transcript, TranscriptMigrationStatus,
};

const CLAUDE_CONFIG_DIR: &str = "CLAUDE_CONFIG_DIR";

/// 这次启动的 Claude 会读哪个配置目录：会话环境里设了就用它；被 `env_remove` 摘掉则回到
/// `~/.claude`；否则沿用进程环境。包装器若在内部再改目录，这里看不到——那种情况下
/// 原件仍在包装器目录里，多复制一份到默认目录无害。
pub(super) fn target_claude_config_dir(
    env_vars: &HashMap<String, String>,
    env_remove: &[String],
    process_env_dir: Option<String>,
    home: Option<PathBuf>,
) -> Option<PathBuf> {
    let nonblank = |value: &String| !value.trim().is_empty();
    if let Some(dir) = env_vars.get(CLAUDE_CONFIG_DIR).filter(|v| nonblank(v)) {
        return Some(PathBuf::from(dir.trim()));
    }
    let removed = env_remove.iter().any(|name| name == CLAUDE_CONFIG_DIR);
    if !removed {
        if let Some(dir) = process_env_dir.filter(nonblank) {
            return Some(PathBuf::from(dir.trim()));
        }
    }
    home.map(|home| home.join(".claude"))
}

/// 自定义启动程序的 resume：把参数里的 id 换成 transcript 的完整路径。
/// 找不到 transcript 或参数里没有这个 id 时返回 `false`，由调用方走复制对齐。
pub(super) fn resume_wrapper_by_path(
    args: &mut [String],
    resume_id: &str,
    hint: Option<&Path>,
    roots: &[PathBuf],
) -> bool {
    let Some(path) = newest_transcript(resume_id, hint, roots) else {
        return false;
    };
    // 非 UTF-8 路径转成字符串会变样，不能用。
    path.to_str()
        .is_some_and(|path| cc_cli_adapters::resume_claude_by_transcript(args, resume_id, path))
}

impl TerminalService {
    /// 本机 Claude 带 resume id 启动时调用。失败只记日志，不阻断启动。
    pub(super) fn align_claude_resume_transcript(
        &self,
        session_id: &str,
        launch_id: Option<&str>,
        resume_id: &str,
        env_vars: &HashMap<String, String>,
        env_remove: &[String],
        hint: Option<&Path>,
    ) {
        let Some(target) = target_claude_config_dir(
            env_vars,
            env_remove,
            std::env::var(CLAUDE_CONFIG_DIR).ok(),
            dirs::home_dir(),
        ) else {
            return;
        };
        let outcome = ensure_resume_transcript(resume_id, &target, hint, &lookup_projects_roots());
        match outcome.status {
            TranscriptMigrationStatus::Copied => {
                info!(
                    session_id = %session_id,
                    resume_id = %resume_id,
                    source = ?outcome.source,
                    target = %target.display(),
                    "claude resume: transcript copied into the config dir this launch reads"
                );
                if let Some(emitter) = self.emitter.read().as_ref() {
                    let _ = emitter.emit(
                        EV::TERMINAL_LAUNCH_WARNING,
                        serde_json::json!({
                            "kind": "resumeTranscriptCopied",
                            "sessionId": session_id,
                            "launchId": launch_id,
                            "resumeId": resume_id,
                            "cliTool": "claude",
                            "source": outcome.source,
                            "target": target.display().to_string(),
                        }),
                    );
                }
            }
            TranscriptMigrationStatus::NotFound => warn!(
                session_id = %session_id,
                resume_id = %resume_id,
                target = %target.display(),
                "claude resume: transcript not found in any known config dir"
            ),
            TranscriptMigrationStatus::Failed => warn!(
                session_id = %session_id,
                resume_id = %resume_id,
                source = ?outcome.source,
                target = %target.display(),
                error = ?outcome.error,
                "claude resume: failed to copy transcript; resume may not find the conversation"
            ),
            TranscriptMigrationStatus::AlreadyPresent | TranscriptMigrationStatus::InvalidId => {}
        }
    }
}

#[cfg(test)]
#[path = "resume_transcript_tests.rs"]
mod tests;
