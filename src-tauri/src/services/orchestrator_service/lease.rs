//! 编排宿主租约（docs/123 §5.2，route B S1）：桌面编排 `start()` 在驱动器起来之前申请
//! `orchestration_leases` 租约，每 10 秒心跳，服务器停下后释放。
//!
//! S1 行为中性：桌面今天就是唯一宿主，拿不到租约也照常起驱动器、照常写编排表，
//! 只记日志。`orchestrator.leaseEnforce`（默认关）在 S1 同样不拦截，只把「租约在别人
//! 手里」从 info 提到 warn；真正按租约放行 / 拦截由 S4（fencing）、S8（daemon 宿主）接上。
use super::*;
use cc_panes_core::models::orchestration_lease::{
    LeaseOwner, LeaseOwnerKind, ORCHESTRATOR_PROTOCOL,
};
use cc_panes_core::repository::LeaseRepository;
use cc_panes_core::services::{run_lease_heartbeat, LeaseService};

/// 正在心跳的桌面租约。`stop` 之前一直由心跳任务续期 / 失而复得。
pub(super) struct DesktopLease {
    service: Arc<LeaseService>,
    heartbeat: tokio::task::JoinHandle<()>,
}

/// 桌面的租约身份：本进程的 `app_instance_id`、pid、编排 `startedAt`（与 manifest 一致）。
pub(super) fn desktop_lease_owner(started_at: u64) -> LeaseOwner {
    LeaseOwner {
        id: cc_panes_core::services::app_instance_id().to_string(),
        kind: LeaseOwnerKind::Desktop,
        pid: std::process::id(),
        started_at: i64::try_from(started_at).unwrap_or(i64::MAX),
        protocol: ORCHESTRATOR_PROTOCOL,
    }
}

/// 起心跳任务（首个 tick 立即申请）。必须在编排 runtime 里调用。
/// 拿不到租约仓库（未 manage）时返回 None，编排照常运行。
pub(super) fn start_desktop_lease(
    repo: Option<Arc<LeaseRepository>>,
    owner: LeaseOwner,
    enforce: bool,
) -> Option<DesktopLease> {
    let Some(repo) = repo else {
        warn!("[orchestrator] lease repository not managed; running without a host lease");
        return None;
    };
    info!(
        owner = %owner.id,
        enforce,
        "[orchestrator] starting orchestration lease heartbeat (S1: log only, never blocks)"
    );
    let service = Arc::new(LeaseService::new((*repo).clone(), owner));
    let heartbeat = tokio::spawn(run_lease_heartbeat(service.clone(), enforce));
    Some(DesktopLease { service, heartbeat })
}

impl DesktopLease {
    /// 停心跳并释放。先 abort 并等心跳任务结束：tick 内部没有 await，等到之后不会再有
    /// 正在进行的申请，释放之后也就不会被自己重新拿回去。
    pub(super) async fn stop(self) {
        self.heartbeat.abort();
        let _ = self.heartbeat.await;
        match self.service.release() {
            Ok(true) => info!("[orchestrator] orchestration lease released"),
            Ok(false) => info!("[orchestrator] orchestration lease was not held at shutdown"),
            Err(error) => warn!("[orchestrator] could not release orchestration lease: {error}"),
        }
    }

    #[cfg(test)]
    pub(super) fn service(&self) -> &Arc<LeaseService> {
        &self.service
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cc_panes_core::models::orchestration_lease::ORCHESTRATION_LEASE_NAME;
    use cc_panes_core::repository::Database;

    fn repo() -> Arc<LeaseRepository> {
        Arc::new(LeaseRepository::new(Arc::new(
            Database::new_fallback().unwrap(),
        )))
    }

    #[tokio::test(start_paused = true)]
    async fn desktop_lease_is_acquired_at_start_and_released_clean_on_stop() {
        let repo = repo();
        let lease = start_desktop_lease(Some(repo.clone()), desktop_lease_owner(1_234), false)
            .expect("repo present");
        tokio::task::yield_now().await;
        let fence = lease.service().fence().expect("acquired on the first tick");
        assert_eq!(fence.epoch, 1);
        assert_eq!(fence.owner_id, cc_panes_core::services::app_instance_id());
        let row = repo.read(ORCHESTRATION_LEASE_NAME).unwrap().unwrap();
        assert_eq!(row.owner_kind.as_deref(), Some("desktop"));
        assert_eq!(row.pid, Some(i64::from(std::process::id())));
        assert_eq!(row.started_at, Some(1_234));

        lease.stop().await;
        let row = repo.read(ORCHESTRATION_LEASE_NAME).unwrap().unwrap();
        assert_eq!(row.owner_id, None);
        assert!(row.released_clean);
        assert_eq!(row.epoch, 1);
    }

    /// Held by someone else: S1 only logs. The lease handle still exists and the
    /// caller goes on (the driver is not gated), with or without enforce.
    #[tokio::test(start_paused = true)]
    async fn lease_held_elsewhere_never_blocks_start() {
        for enforce in [false, true] {
            let repo = repo();
            let other = LeaseOwner {
                id: "daemon-x".into(),
                kind: LeaseOwnerKind::Daemon,
                pid: 9,
                started_at: 0,
                protocol: ORCHESTRATOR_PROTOCOL,
            };
            repo.try_acquire(ORCHESTRATION_LEASE_NAME, &other, chrono::Utc::now())
                .unwrap();
            let lease = start_desktop_lease(Some(repo.clone()), desktop_lease_owner(1), enforce)
                .expect("handle even when the lease is taken");
            tokio::task::yield_now().await;
            assert_eq!(lease.service().fence(), None);
            lease.stop().await;
            let row = repo.read(ORCHESTRATION_LEASE_NAME).unwrap().unwrap();
            assert_eq!(
                row.owner_id.as_deref(),
                Some("daemon-x"),
                "stop leaves it alone"
            );
        }
    }

    #[test]
    fn missing_repository_runs_without_a_lease() {
        assert!(start_desktop_lease(None, desktop_lease_owner(1), false).is_none());
    }
}
