//! 补拍周期扫描（M3b-2）。
//!
//! 前端拍照上传后，会话继续产出的 delta 会越攒越大；超过阈值时经 control
//! 广播 `{"type":"checkpointRequest","sessionId"}` 催前端重拍。语义要点：
//! - **无照片不催**——首拍由前端边沿触发（`TerminalService::sessions_needing_checkpoint`
//!   已内置该判定）；
//! - best-effort：单次丢失无补救，条件仍满足时下一轮扫描重发（契约表
//!   `terminal-checkpoint-request` 的 `BestEffortWithResend`）；
//! - 每会话节流 ≥60s，不挂输出热路径（独立线程，形态同 session_reaper）。

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use cc_panes_core::services::TerminalService;
use tracing::debug;

use crate::ws_emitter::WsEmitter;

const SCAN_INTERVAL: Duration = Duration::from_secs(30);
/// pushed_seq − 照片锚点超过该值才催。原设计定值 4MB；手机打开会话要下载并重放
/// 「照片 + 其后的 delta」，4MB 的 delta 在手机上要卡好几秒，降到 1MB（每会话仍 ≥60s 节流）。
const CHECKPOINT_DELTA_THRESHOLD_BYTES: u64 = 1024 * 1024;
/// 同一会话两次补拍请求的最小间隔。
const PER_SESSION_THROTTLE: Duration = Duration::from_secs(60);

/// 纯判定：候选中过滤掉节流窗口内已催过的会话，并把放行的记入节流表。
/// 同时清掉节流表里已不在候选中的过期项，防 map 随会话生灭无界增长。
pub fn select_throttled(
    candidates: Vec<String>,
    last_requested: &mut HashMap<String, Instant>,
    now: Instant,
    throttle: Duration,
) -> Vec<String> {
    last_requested.retain(|session_id, requested_at| {
        candidates.contains(session_id) || now.saturating_duration_since(*requested_at) < throttle
    });
    candidates
        .into_iter()
        .filter(|session_id| {
            let recently = last_requested
                .get(session_id)
                .is_some_and(|at| now.saturating_duration_since(*at) < throttle);
            if recently {
                return false;
            }
            last_requested.insert(session_id.clone(), now);
            true
        })
        .collect()
}

/// 30s 周期扫描线程（形态同 `session_reaper::spawn_session_reaper`）。
pub fn spawn_checkpoint_monitor(service: Arc<TerminalService>, emitter: Arc<WsEmitter>) {
    cc_panes_core::pty::thread::spawn_optional("cc-panes-checkpoint-monitor", move || {
        let mut last_requested: HashMap<String, Instant> = HashMap::new();
        loop {
            std::thread::sleep(SCAN_INTERVAL);
            let candidates = service.sessions_needing_checkpoint(CHECKPOINT_DELTA_THRESHOLD_BYTES);
            if candidates.is_empty() {
                continue;
            }
            let now = Instant::now();
            for session_id in
                select_throttled(candidates, &mut last_requested, now, PER_SESSION_THROTTLE)
            {
                debug!(session_id, "requesting checkpoint refresh from clients");
                emitter.publish_checkpoint_request(&session_id);
            }
        }
    });
}

#[cfg(test)]
#[path = "checkpoint_monitor_tests.rs"]
mod tests;
