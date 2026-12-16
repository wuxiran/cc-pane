//! 按适配器声明的 [`ResumeIdStrategy`] 启动会话 id 捕获；这里不认具体 CLI。

use super::cursor_chat_capture::{CursorChatCapture, CursorChatCaptureContext};
use super::freehand_session_capture::{self, FreehandSessionCaptureContext};
use super::osc_resume_capture::{OscCaptureContext, OscResumeCapture};
use crate::events::EventEmitter;
use cc_cli_adapters::{ResumeIdStrategy, SessionStore};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::SystemTime;

pub(super) struct ResumeCaptureContext {
    pub session_id: String,
    pub runtime_kind: String,
    pub launch_id: Option<String>,
    pub project_path: String,
    pub workspace_path: Option<String>,
    pub wsl_distro: Option<String>,
    pub launch_started_at: SystemTime,
    /// 恢复已有会话：id 已知，不扫目录（避免把同 cwd 的新会话绑到旧会话）。
    pub resuming: bool,
    /// CLI 的实际启动目录，WSL 下为发行版内路径。
    pub capture_cwd: String,
    /// 标题兜底扫描的候选目录。
    pub rollout_cwds: Vec<String>,
    /// 会话用了登录账号时的 CLI 主目录；`None` = 默认目录。
    pub login_account_dir: Option<PathBuf>,
}

#[derive(Debug, Default, PartialEq, Eq)]
struct CapturePlan {
    /// 监听终端标题。恢复会话与 SSH 也监听：标题是 CLI 自报的，不会绑错。
    title: bool,
    title_fallback: bool,
    scan: Option<SessionStore>,
}

fn capture_plan(strategy: ResumeIdStrategy, runtime_kind: &str, resuming: bool) -> CapturePlan {
    match strategy {
        ResumeIdStrategy::TerminalTitle { fallback } => CapturePlan {
            title: true,
            title_fallback: !resuming && fallback.runtimes.supports(runtime_kind),
            scan: None,
        },
        ResumeIdStrategy::DirectoryScan(scan) => CapturePlan {
            scan: (!resuming && scan.runtimes.supports(runtime_kind)).then_some(scan.store),
            ..Default::default()
        },
        // 预发号在启动前已确定；hook 与会话索引各有自己的上报通道。
        ResumeIdStrategy::Issued
        | ResumeIdStrategy::HookReport { .. }
        | ResumeIdStrategy::SessionIndex { .. }
        | ResumeIdStrategy::Unsupported => CapturePlan::default(),
    }
}

/// 目录扫描在后台线程自行收尾；标题捕获器返回给 PTY 读线程逐块喂数据。
pub(super) fn start(
    strategy: ResumeIdStrategy,
    ctx: ResumeCaptureContext,
    emitter: &Arc<dyn EventEmitter>,
) -> Option<OscResumeCapture> {
    let plan = capture_plan(strategy, &ctx.runtime_kind, ctx.resuming);
    match plan.scan {
        Some(SessionStore::CursorChats) => {
            CursorChatCapture::start(
                CursorChatCaptureContext {
                    session_id: ctx.session_id,
                    runtime_kind: ctx.runtime_kind,
                    launch_id: ctx.launch_id,
                    project_path: ctx.project_path,
                    workspace_path: ctx.workspace_path,
                    wsl_distro: ctx.wsl_distro,
                    launch_started_at: ctx.launch_started_at,
                    capture_cwd: Some(ctx.capture_cwd),
                },
                emitter.clone(),
            );
            return None;
        }
        Some(SessionStore::FreehandSessions) => {
            freehand_session_capture::start(
                FreehandSessionCaptureContext {
                    session_id: ctx.session_id,
                    launch_id: ctx.launch_id,
                    project_path: ctx.project_path,
                    workspace_path: ctx.workspace_path,
                    launch_started_at: ctx.launch_started_at,
                    capture_cwd: ctx.capture_cwd,
                },
                emitter.clone(),
            );
            return None;
        }
        Some(store @ SessionStore::CodexRollouts) => {
            // rollout 扫描目前只作为标题捕获的兜底实现，没有独立入口。
            tracing::warn!(
                session_id = %ctx.session_id,
                source = store.source(),
                "resume capture: no standalone scanner for this session store"
            );
            return None;
        }
        None => {}
    }
    plan.title.then(|| {
        OscResumeCapture::new(
            OscCaptureContext {
                session_id: ctx.session_id,
                runtime_kind: ctx.runtime_kind,
                launch_id: ctx.launch_id,
                project_path: ctx.project_path,
                workspace_path: ctx.workspace_path,
                wsl_distro: ctx.wsl_distro,
                rollout_cwds: ctx.rollout_cwds,
                launch_started_at: ctx.launch_started_at,
                rollout_fallback: plan.title_fallback,
                codex_home: ctx.login_account_dir,
            },
            emitter.clone(),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use cc_cli_adapters::resume_id_strategy_for;

    fn plan(cli: &str, runtime_kind: &str, resuming: bool) -> CapturePlan {
        capture_plan(resume_id_strategy_for(cli), runtime_kind, resuming)
    }

    fn title(title_fallback: bool) -> CapturePlan {
        CapturePlan {
            title: true,
            title_fallback,
            scan: None,
        }
    }

    fn scan(store: SessionStore) -> CapturePlan {
        CapturePlan {
            scan: Some(store),
            ..Default::default()
        }
    }

    /// 与按 CLI 写死时的启动条件逐项对照。
    #[test]
    fn capture_matrix_matches_the_former_per_cli_conditions() {
        assert_eq!(plan("codex", "local", false), title(true));
        assert_eq!(plan("codex", "wsl", false), title(true));
        assert_eq!(plan("codex", "ssh", false), title(false));
        assert_eq!(plan("codex", "local", true), title(false));

        for runtime in ["local", "wsl"] {
            assert_eq!(
                plan("cursor", runtime, false),
                scan(SessionStore::CursorChats)
            );
        }
        assert_eq!(plan("cursor", "ssh", false), CapturePlan::default());
        assert_eq!(plan("cursor", "local", true), CapturePlan::default());

        assert_eq!(
            plan("freehand", "local", false),
            scan(SessionStore::FreehandSessions)
        );
        for (runtime, resuming) in [("wsl", false), ("ssh", false), ("local", true)] {
            assert_eq!(plan("freehand", runtime, resuming), CapturePlan::default());
        }

        for cli in ["claude", "grok", "antigravity", "pi", "omp", "opencode"] {
            assert_eq!(plan(cli, "local", false), CapturePlan::default(), "{cli}");
        }
    }
}
