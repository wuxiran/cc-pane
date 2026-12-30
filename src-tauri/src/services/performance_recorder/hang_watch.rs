//! 界面卡死自动留证据：页面每 2 秒报一次心跳，可见却停了 [`HANG_AFTER`] 就算卡死，立刻把
//! 当时的状态和调用栈写进 `<性能记录目录>/hangs/`。
//!
//! 判定在独立线程里做，主线程和页面都卡住时照样能写。不记录终端正文或输入。

use super::{now_ms, DiagnosticEvent, EventKind, PerformanceRecorder};
use cc_panes_core::services::{DiagnosticProcess, SystemStatsService};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const HANG_AFTER: Duration = Duration::from_secs(8);
const POLL: Duration = Duration::from_secs(1);
/// 监视线程自己都停了这么久，说明电脑睡眠或进程被挂起，不是页面卡死。
const SUSPENDED_AFTER: Duration = Duration::from_secs(5);
/// 反复卡顿时，两次采集之间的最小间隔。
const CAPTURE_COOLDOWN: Duration = Duration::from_secs(60);
const KEPT_INCIDENTS: usize = 10;
const SAMPLED_RENDERERS: usize = 2;

#[derive(Debug, PartialEq, Eq)]
enum Change {
    Hung { stalled: Duration },
    Recovered { stalled: Duration },
}

/// 纯状态机，时间由调用方给。
#[derive(Debug, Default)]
pub(super) struct HangDetector {
    /// 最近一次心跳；页面隐藏或还没加载时为 None，不判定。
    last_beat: Option<Instant>,
    last_poll: Option<Instant>,
    /// 正在卡死：卡死前最后一次心跳的时间。
    hung_since: Option<Instant>,
}

impl HangDetector {
    pub(super) fn beat(&mut self, now: Instant, visible: bool) {
        self.last_beat = visible.then_some(now);
    }

    fn poll(&mut self, now: Instant) -> Option<Change> {
        let suspended = self
            .last_poll
            .replace(now)
            .is_some_and(|last| now.saturating_duration_since(last) >= SUSPENDED_AFTER);
        if let Some(since) = self.hung_since {
            if self.last_beat == Some(since) {
                return None;
            }
            self.hung_since = None;
            let resumed_at = self.last_beat.unwrap_or(now);
            return Some(Change::Recovered {
                stalled: resumed_at.saturating_duration_since(since),
            });
        }
        let last_beat = self.last_beat?;
        if suspended {
            self.last_beat = Some(now);
            return None;
        }
        let stalled = now.saturating_duration_since(last_beat);
        if stalled < HANG_AFTER {
            return None;
        }
        self.hung_since = Some(last_beat);
        Some(Change::Hung { stalled })
    }
}

pub(super) fn spawn(recorder: Arc<PerformanceRecorder>, manifest: PathBuf) -> std::io::Result<()> {
    std::thread::Builder::new()
        .name("hang-watch".into())
        .spawn(move || run(&recorder, &manifest))
        .map(|_| ())
}

fn run(recorder: &PerformanceRecorder, manifest: &Path) {
    let directory = recorder.directory.join("hangs");
    if let Some(newest) = incident_ids(&directory).last() {
        recorder.last_hang.store(*newest, Ordering::Relaxed);
    }
    let stats = SystemStatsService::new();
    let mut last_capture: Option<Instant> = None;
    let mut open: Option<(PathBuf, Value)> = None;
    while !recorder.stop.load(Ordering::Acquire) {
        std::thread::sleep(POLL);
        let change = lock(&recorder.hang).poll(Instant::now());
        match change {
            Some(Change::Hung { stalled }) => {
                recorder.record_event(event(EventKind::UiHang));
                if last_capture.is_some_and(|at| at.elapsed() < CAPTURE_COOLDOWN) {
                    continue;
                }
                last_capture = Some(Instant::now());
                match capture(recorder, &stats, manifest, &directory, stalled) {
                    Ok(incident) => open = Some(incident),
                    Err(error) => tracing::warn!(%error, "UI hang could not be recorded"),
                }
            }
            Some(Change::Recovered { stalled }) => {
                recorder.record_event(event(EventKind::UiHangRecovered));
                tracing::warn!(
                    stalled_ms = stalled.as_millis() as u64,
                    "UI recovered from a hang"
                );
                if let Some((path, mut incident)) = open.take() {
                    incident["recoveredAfterMs"] = json!(stalled.as_millis() as u64);
                    if let Err(error) = write_json(&path, &incident) {
                        tracing::warn!(%error, "UI hang record could not be updated");
                    }
                }
            }
            None => {}
        }
    }
}

fn event(kind: EventKind) -> DiagnosticEvent {
    DiagnosticEvent {
        kind,
        session_id: None,
        end_seq: None,
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|error| error.into_inner())
}

/// 先写状态再采调用栈：用户很可能马上强制退出。
fn capture(
    recorder: &PerformanceRecorder,
    stats: &SystemStatsService,
    manifest: &Path,
    directory: &Path,
    stalled: Duration,
) -> std::io::Result<(PathBuf, Value)> {
    std::fs::create_dir_all(directory)?;
    let id = now_ms();
    let daemon = super::daemon_pid(manifest);
    // CPU 占用要两次采样才算得出来。
    stats.get_diagnostic_processes(daemon);
    std::thread::sleep(Duration::from_millis(500));
    let processes = stats.get_diagnostic_processes(daemon);
    let (frontend_age_ms, frontend) = recorder.frontend_state();
    let targets = sample_targets(&processes);
    let incident = json!({
        "schemaVersion": 1,
        "timestampMs": id,
        "version": recorder.version,
        "platform": std::env::consts::OS,
        "stalledMs": stalled.as_millis() as u64,
        "recoveredAfterMs": null,
        "processes": processes,
        "frontendAgeMs": frontend_age_ms,
        "frontend": frontend,
        "callStacks": cfg!(target_os = "macos"),
    });
    let path = directory.join(format!("hang-{id}.json"));
    write_json(&path, &incident)?;
    recorder.last_hang.store(id, Ordering::Relaxed);
    tracing::warn!(record = %path.display(), stalled_ms = stalled.as_millis() as u64, "UI hang detected");
    prune(directory);
    #[cfg(target_os = "macos")]
    for (role, pid) in targets {
        sample_call_stack(pid, directory.join(format!("hang-{id}-{role}-{pid}.txt")));
    }
    #[cfg(not(target_os = "macos"))]
    let _ = targets;
    Ok((path, incident))
}

/// 主程序，加上最忙的几个页面进程：内置浏览器等会让页面进程多达几十个（实际卡死时有 24 个），
/// 死循环的那个 CPU 最高。
fn sample_targets(processes: &[DiagnosticProcess]) -> Vec<(&'static str, u32)> {
    let mut renderers: Vec<_> = processes.iter().filter(|p| p.role == "renderer").collect();
    renderers.sort_by(|a, b| {
        let cpu = |process: &DiagnosticProcess| process.cpu_percent.unwrap_or_default();
        cpu(b).total_cmp(&cpu(a))
    });
    processes
        .iter()
        .filter(|process| process.role == "app")
        .chain(renderers.into_iter().take(SAMPLED_RENDERERS))
        .map(|process| (process.role, process.pid))
        .collect()
}

/// 系统自带的 `sample`：只读采样 2 秒，不停住目标进程。单独的线程里等它结束并回收。
#[cfg(target_os = "macos")]
fn sample_call_stack(pid: u32, output: PathBuf) {
    use std::process::{Command, Stdio};
    const TIMEOUT: Duration = Duration::from_secs(60);
    let spawned = std::thread::Builder::new()
        .name("hang-sample".into())
        .spawn(move || {
            let child = Command::new("/usr/bin/sample")
                .args([&pid.to_string(), "2", "10", "-file"])
                .arg(&output)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn();
            let mut child = match child {
                Ok(child) => child,
                Err(error) => {
                    tracing::warn!(pid, %error, "call-stack sampling could not start");
                    return;
                }
            };
            let started = Instant::now();
            loop {
                match child.try_wait() {
                    Ok(Some(status)) if status.success() => return,
                    Ok(Some(status)) => {
                        tracing::warn!(pid, %status, "call-stack sampling failed");
                        return;
                    }
                    Ok(None) if started.elapsed() < TIMEOUT => {
                        std::thread::sleep(Duration::from_millis(200));
                    }
                    Ok(None) | Err(_) => {
                        let _ = child.kill();
                        let _ = child.wait();
                        tracing::warn!(pid, "call-stack sampling timed out");
                        return;
                    }
                }
            }
        });
    if let Err(error) = spawned {
        tracing::warn!(pid, %error, "call-stack sampling could not start");
    }
}

fn write_json(path: &Path, value: &Value) -> std::io::Result<()> {
    std::fs::write(path, serde_json::to_vec_pretty(value)?)
}

/// `hang-<毫秒>.json` / `hang-<毫秒>-<角色>-<pid>.txt` 里的毫秒；别的文件不认。
fn incident_id(name: &str) -> Option<u64> {
    let rest = name.strip_prefix("hang-")?;
    let digits = rest.split(['-', '.']).next()?;
    digits.parse().ok()
}

fn incident_ids(directory: &Path) -> Vec<u64> {
    let mut ids: Vec<u64> = std::fs::read_dir(directory)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| incident_id(&entry.file_name().to_string_lossy()))
        .collect();
    ids.sort_unstable();
    ids.dedup();
    ids
}

fn prune(directory: &Path) {
    let ids = incident_ids(directory);
    let Some(oldest_kept) = ids
        .len()
        .checked_sub(KEPT_INCIDENTS)
        .map(|index| ids[index])
    else {
        return;
    };
    for entry in std::fs::read_dir(directory).into_iter().flatten().flatten() {
        if incident_id(&entry.file_name().to_string_lossy()).is_some_and(|id| id < oldest_kept) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

#[cfg(test)]
#[path = "hang_watch_tests.rs"]
mod tests;
