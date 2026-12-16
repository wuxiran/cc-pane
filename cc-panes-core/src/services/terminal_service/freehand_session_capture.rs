//! Freehand resume id：启动后扫描 `$FREEHAND_HOME/sessions/*/session.json`。
//!
//! Freehand 没有发号 flag，也不把会话 id 写进终端标题；交互会话在 TUI 启动时（回答完信任
//! 提示后）建 `sessions/<id>/session.json`。策略与 Cursor 的 meta.json 扫描一致：新会话启动后
//! 后台轮询，匹配 cwd + created ≥ launch，emit `terminal-resume-id-detected`
//! （source = `freehand-session-scan`）供 bind_resume_id 落库。只做本机（docs/118）。

use crate::constants::events as EV;
use crate::events::EventEmitter;
use crate::services::freehand_session_service;
use std::sync::Arc;
use std::time::{Duration, SystemTime};
use tracing::{info, warn};

const MAX_ATTEMPTS: u32 = 60;
const EARLY_DELAY_MS: u64 = 500;
const LATE_DELAY_MS: u64 = 2_000;
pub(super) const SOURCE: &str = cc_cli_adapters::SessionStore::FreehandSessions.source();

#[derive(Clone)]
pub(super) struct FreehandSessionCaptureContext {
    pub session_id: String,
    pub launch_id: Option<String>,
    pub project_path: String,
    pub workspace_path: Option<String>,
    pub launch_started_at: SystemTime,
    pub capture_cwd: String,
}

/// 启动后台扫描线程（线程自管生命周期，找到或次数耗尽即退出）。
pub(super) fn start(ctx: FreehandSessionCaptureContext, emitter: Arc<dyn EventEmitter>) {
    if let Err(error) = std::thread::Builder::new()
        .name(format!(
            "freehand-session-scan-{}",
            &ctx.session_id[..8.min(ctx.session_id.len())]
        ))
        .spawn(move || run_scan(ctx, emitter))
    {
        warn!(%error, "Freehand resume scan unavailable: thread creation failed");
    }
}

fn run_scan(ctx: FreehandSessionCaptureContext, emitter: Arc<dyn EventEmitter>) {
    for attempt in 1..=MAX_ATTEMPTS {
        match freehand_session_service::detect_session_after(
            &ctx.capture_cwd,
            ctx.launch_started_at,
        ) {
            Ok(Some(resume_id)) => {
                info!(
                    session_id = %ctx.session_id,
                    resume_session_id = %resume_id,
                    attempt,
                    "freehand: session id detected via session.json scan"
                );
                let _ = emitter.emit(
                    EV::TERMINAL_RESUME_ID_DETECTED,
                    serde_json::json!({
                        "sessionId": ctx.session_id,
                        "resumeSessionId": resume_id,
                        "source": SOURCE,
                        "cliTool": "freehand",
                        "runtimeKind": "local",
                        "launchId": ctx.launch_id,
                        "projectPath": ctx.project_path,
                        "workspacePath": ctx.workspace_path,
                    }),
                );
                return;
            }
            Ok(None) => {}
            Err(error) => {
                if attempt == 1 || attempt % 10 == 0 {
                    warn!(
                        session_id = %ctx.session_id,
                        attempt,
                        error = %error,
                        "freehand-session-scan: detect failed"
                    );
                }
            }
        }
        let delay = if attempt < 8 {
            EARLY_DELAY_MS
        } else {
            LATE_DELAY_MS
        };
        std::thread::sleep(Duration::from_millis(delay));
    }
    info!(
        session_id = %ctx.session_id,
        "freehand-session-scan: exhausted attempts without detecting a session id"
    );
}
