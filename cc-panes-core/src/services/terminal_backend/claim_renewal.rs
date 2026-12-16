//! 写权限租约的续租：后台线程、丢租判定与通知钩子。

use super::*;

/// 续租间隔：取 daemon 侧 TTL(30s) 的三分之一，容忍两次连续失败仍不掉租。
const CLAIM_RENEW_INTERVAL: std::time::Duration = std::time::Duration::from_secs(10);
/// 续租并发度。逐条同步续租撑不住规模：实测一个 daemon 可带 60+ 会话，
/// 单请求超时 2s，串行一轮最坏 120s，远超 30s TTL —— 租约会自己掉，
/// 然后被别的实例接手（docs/61 评审 #3）。
const CLAIM_RENEW_CONCURRENCY: usize = 16;
/// 一轮续租的总预算。超出即放弃本轮剩余项，等下一轮，
/// 避免慢 daemon 让续租线程无限堆积。
const CLAIM_RENEW_ROUND_BUDGET: std::time::Duration = std::time::Duration::from_secs(18);

/// 丢租通知钩子。续租线程跑在后台，丢租若只写日志，用户会遇到"这个终端突然
/// 打不了字了"而毫无解释（docs/61 评审 #3/#9）。宿主（Tauri/web）注册回调后
/// 可以把它转成事件推给前端，让 UI 切成持久只读态。
pub type ClaimLostHook = Box<dyn Fn(&str) + Send + Sync>;
static CLAIM_LOST_HOOK: std::sync::OnceLock<ClaimLostHook> = std::sync::OnceLock::new();

/// 注册丢租回调。只允许注册一次（后续调用被忽略），避免多处覆盖导致通知丢失。
pub fn set_claim_lost_hook(hook: ClaimLostHook) {
    let _ = CLAIM_LOST_HOOK.set(hook);
}

fn report_claim_lost(session_id: &str) {
    if let Some(hook) = CLAIM_LOST_HOOK.get() {
        hook(session_id);
    }
}

pub(super) type OwnedLeases =
    std::sync::Mutex<std::collections::HashMap<String, Arc<OwnedSessionLease>>>;

/// 续租判定丢租后的移除：只有表里**仍是本轮续租用的那份租约**才移除并上报。
///
/// 续租请求在途时用户可能刚强制抢回（`force_adopt_session` 换入新租约）：
/// 旧租约的 409 是抢回之前的裁决，若照删就会把刚抢到的写权限从续租表里摘掉，
/// 30s 后真掉租，且前端被错误地打回只读。`Arc::ptr_eq` 复核挡住这一手。
pub(super) fn remove_lost_lease(
    owned: &OwnedLeases,
    session_id: &str,
    lease: &Arc<OwnedSessionLease>,
) -> bool {
    let Ok(mut guard) = owned.lock() else {
        return false;
    };
    if !guard
        .get(session_id)
        .is_some_and(|current| Arc::ptr_eq(current, lease))
    {
        tracing::debug!(
            session_id = %session_id,
            "stale renewal verdict ignored; lease was replaced (force adopt)"
        );
        return false;
    }
    guard.remove(session_id);
    true
}

/// 处理一次续租裁决；返回 `true` 表示真的丢租、需要上报 `report_claim_lost`。
///
/// - `HeldByOther`（409）：被别的实例接手。移出续租表并上报，**不重试抢占**——
///   两个实例交替抢租约会让输入交错。
/// - `SessionGone`（`SESSION_NOT_FOUND`）：会话已退出/被回收。移出续租表但**不上报**：
///   没有任何实例持有它，上报会让前端在一个死会话上挂出「写权限由另一个
///   CC-Panes 实例持有」横幅——单实例用户看到的就是「自己抢自己」。
/// - 请求失败：保留，下一轮再试。
pub(super) fn settle_renewal(
    owned: &OwnedLeases,
    session_id: &str,
    lease: &Arc<OwnedSessionLease>,
    outcome: &AppResult<ClaimOutcome>,
) -> bool {
    match outcome {
        Ok(ClaimOutcome::Granted) => false,
        Ok(ClaimOutcome::HeldByOther) => {
            let lost = remove_lost_lease(owned, session_id, lease);
            if lost {
                tracing::warn!(
                    session_id = %session_id,
                    "lost session write claim; dropping to read-only"
                );
            }
            lost
        }
        Ok(ClaimOutcome::SessionGone) => {
            if remove_lost_lease(owned, session_id, lease) {
                tracing::debug!(
                    session_id = %session_id,
                    "session gone; dropping its write claim from renewal (not a lease loss)"
                );
            }
            false
        }
        Err(error) => {
            tracing::debug!(
                session_id = %session_id,
                err = %error,
                "claim renew failed; will retry next tick"
            );
            false
        }
    }
}

/// Per-session cancellation fence. Release and renewal serialize on this gate, so a renewal that
/// already took a snapshot cannot re-claim the daemon lease after detach has completed.
#[derive(Debug, Default)]
pub(super) struct OwnedSessionLease {
    pub(super) gate: std::sync::Mutex<()>,
}

/// 起续租线程。线程只持 `Weak`，最后一个 backend 释放后自行退出。
pub(super) fn spawn_claim_renewal(
    client: &TerminalDaemonClient,
    owned_sessions: &Arc<OwnedLeases>,
) {
    let client = client.clone();
    let owned = Arc::downgrade(owned_sessions);
    if let Err(error) = std::thread::Builder::new()
        .name("cc-panes-claim-renew".to_string())
        .spawn(move || {
            loop {
                std::thread::sleep(CLAIM_RENEW_INTERVAL);
                // 所有 backend 都已释放 → 退出，不再续租。
                let Some(owned) = owned.upgrade() else { break };
                renew_round(&client, &owned);
            }
        })
    {
        tracing::error!(err = %error, "failed to start session claim renew thread");
        report_claim_lost("");
    }
}

/// 一轮续租：对此刻的租约快照分批并发续约，并处理裁决。
fn renew_round(client: &TerminalDaemonClient, owned: &Arc<OwnedLeases>) {
    let sessions: Vec<(String, Arc<OwnedSessionLease>)> = match owned.lock() {
        Ok(guard) => guard
            .iter()
            .map(|(session_id, lease)| (session_id.clone(), lease.clone()))
            .collect(),
        Err(_) => return,
    };
    let round_started = std::time::Instant::now();
    // 分批并发续租：批内并行、批间检查预算。
    for chunk in sessions.chunks(CLAIM_RENEW_CONCURRENCY) {
        if round_started.elapsed() >= CLAIM_RENEW_ROUND_BUDGET {
            tracing::warn!(
                remaining = sessions.len(),
                "claim renew round exceeded budget; deferring rest"
            );
            break;
        }
        let handles: Vec<_> = chunk
            .iter()
            .filter_map(|(session_id, lease)| {
                let client = client.clone();
                let session_id = session_id.clone();
                let lease = lease.clone();
                let owned = owned.clone();
                crate::pty::thread::spawn_named("cc-panes-claim-renew-one", move || {
                    renew_one(&client, &owned, session_id, lease)
                }).map_err(|error| {
                    tracing::warn!(%error, "claim renewal thread unavailable; retrying on next bounded sweep");
                }).ok()
            })
            .collect();

        for handle in handles {
            let Ok((session_id, Some((lease, outcome)))) = handle.join() else {
                continue;
            };
            if settle_renewal(owned, &session_id, &lease, &outcome) {
                report_claim_lost(&session_id);
            }
        }
    }
}

/// 会话 id，以及真正发出续约时的（所用租约，裁决）。
type RenewalAttempt = (
    String,
    Option<(Arc<OwnedSessionLease>, AppResult<ClaimOutcome>)>,
);

/// 续约一条租约；返回 `None` 表示它在此期间已被释放或替换。
fn renew_one(
    client: &TerminalDaemonClient,
    owned: &OwnedLeases,
    session_id: String,
    lease: Arc<OwnedSessionLease>,
) -> RenewalAttempt {
    let Ok(_gate) = lease.gate.lock() else {
        return (session_id, None);
    };
    let still_owned = owned
        .lock()
        .ok()
        .and_then(|guard| guard.get(&session_id).cloned())
        .is_some_and(|current| Arc::ptr_eq(&current, &lease));
    if !still_owned {
        return (session_id, None);
    }
    let outcome = client.claim_session_outcome(&session_id, None);
    (session_id, Some((lease.clone(), outcome)))
}
