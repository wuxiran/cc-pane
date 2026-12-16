use super::*;

#[test]
fn browser_process_is_rebuilt_once_then_a_second_failure_exits() {
    let mut state = WebviewRecoveryState::default();

    assert_eq!(
        state.process_failed(ProcessFailureKind::BrowserProcessExited),
        RecoveryAction::RebuildMainWindow
    );
    assert_eq!(state.finish_browser_rebuild(true), RecoveryAction::Ignore);
    assert_eq!(
        state.process_failed(ProcessFailureKind::BrowserProcessExited),
        RecoveryAction::ExitApplication
    );
}

#[test]
fn duplicate_browser_failure_during_rebuild_is_ignored() {
    let mut state = WebviewRecoveryState::default();

    assert_eq!(
        state.process_failed(ProcessFailureKind::BrowserProcessExited),
        RecoveryAction::RebuildMainWindow
    );
    assert_eq!(
        state.process_failed(ProcessFailureKind::BrowserProcessExited),
        RecoveryAction::Ignore
    );
}

#[test]
fn failed_browser_rebuild_exits() {
    let mut state = WebviewRecoveryState::default();

    assert_eq!(
        state.process_failed(ProcessFailureKind::BrowserProcessExited),
        RecoveryAction::RebuildMainWindow
    );
    assert_eq!(
        state.finish_browser_rebuild(false),
        RecoveryAction::ExitApplication
    );
    assert_eq!(
        state.finish_browser_rebuild(true),
        RecoveryAction::ExitApplication,
        "迟到的重建成功不能覆盖已决定的自裁"
    );
}

#[test]
fn renderer_failures_do_not_consume_the_browser_rebuild_attempt() {
    let mut state = WebviewRecoveryState::default();

    assert_eq!(
        state.process_failed(ProcessFailureKind::RenderProcessExited),
        RecoveryAction::ReloadRenderer
    );
    assert_eq!(
        state.process_failed(ProcessFailureKind::RenderProcessUnresponsive),
        RecoveryAction::ReloadRenderer
    );
    assert_eq!(
        state.process_failed(ProcessFailureKind::Other(9)),
        RecoveryAction::Ignore
    );
    assert_eq!(
        state.process_failed(ProcessFailureKind::BrowserProcessExited),
        RecoveryAction::RebuildMainWindow
    );
}

#[test]
fn crashing_renderer_stops_reloading_after_the_budget() {
    let mut state = WebviewRecoveryState::default();
    let t0 = std::time::Instant::now();
    let step = std::time::Duration::from_secs(2);

    for attempt in 0..CRASH_RELOAD_BUDGET {
        assert_eq!(
            state.process_failed_at(
                ProcessFailureKind::RenderProcessExited,
                t0 + step * attempt as u32
            ),
            RecoveryAction::ReloadRenderer,
            "预算内的崩溃仍然自动重载"
        );
    }
    assert_eq!(
        state.process_failed_at(
            ProcessFailureKind::RenderProcessExited,
            t0 + step * CRASH_RELOAD_BUDGET as u32
        ),
        RecoveryAction::Ignore,
        "一加载就崩的页面不能无限重载"
    );
    assert_eq!(
        state.process_failed_at(
            ProcessFailureKind::RenderProcessExited,
            t0 + CRASH_RELOAD_WINDOW + step * CRASH_RELOAD_BUDGET as u32
        ),
        RecoveryAction::ReloadRenderer,
        "窗口期过后恢复自动重载"
    );
}

#[test]
fn unresponsive_renderer_reloads_once_per_cooldown() {
    let mut state = WebviewRecoveryState::default();
    let t0 = std::time::Instant::now();

    assert_eq!(
        state.process_failed_at(ProcessFailureKind::RenderProcessUnresponsive, t0),
        RecoveryAction::ReloadRenderer
    );
    // 冷却期内的重复上报只记日志。
    assert_eq!(
        state.process_failed_at(
            ProcessFailureKind::RenderProcessUnresponsive,
            t0 + std::time::Duration::from_secs(30)
        ),
        RecoveryAction::Ignore
    );
    // 冷却期过后再卡死，允许再 reload 一次。
    assert_eq!(
        state.process_failed_at(
            ProcessFailureKind::RenderProcessUnresponsive,
            t0 + UNRESPONSIVE_RELOAD_COOLDOWN
        ),
        RecoveryAction::ReloadRenderer
    );
}
