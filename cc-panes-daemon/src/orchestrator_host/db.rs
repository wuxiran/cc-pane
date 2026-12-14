//! daemon 宿主的 data.db（docs/123 §5.4）：follower 打开，不跑迁移；窗口在开机时查一次、
//! 每次申请租约前再经 `refresh_follower` 查一次，真正的窗口边界在每次写入的事务里
//! （`follower_write_tx`，租约仓库在 follower 上一律走它）。

use std::path::Path;
use std::sync::Arc;

use cc_panes_core::models::orchestration_lease::LeaseOwner;
use cc_panes_core::repository::{
    daemon_follower_window, Database, FollowerAccess, LeaseRepository, ReadOnlyReason,
};
use cc_panes_core::services::LeaseService;

use super::election::Ineligible;

#[derive(Clone)]
pub struct HostDb {
    db: Arc<Database>,
}

impl HostDb {
    /// 以 daemon 窗口（`53..=LATEST`）打开。打不开（库不存在、比窗口旧、drvfs、非 WAL …）
    /// 返回带错误码的 [`Ineligible::Database`]。
    pub fn open(path: &Path) -> Result<Self, Ineligible> {
        let opened = Database::open_follower(path, daemon_follower_window())
            .map_err(|error| Ineligible::Database(error.code().to_string()))?;
        Ok(Self {
            db: Arc::new(opened.database),
        })
    }

    /// 重查版本；只有窗口内且读写可用才有资格当宿主。
    pub fn writable_in_window(&self) -> Result<(), Ineligible> {
        let status = self
            .db
            .refresh_follower()
            .map_err(|error| Ineligible::NotWritable(error.to_string()))?
            .ok_or_else(|| Ineligible::NotWritable("not a follower".to_string()))?;
        match status.access {
            FollowerAccess::ReadWrite => Ok(()),
            FollowerAccess::ReadOnly(ReadOnlyReason::SchemaNewer) => Err(Ineligible::SchemaNewer {
                found: status.schema_version,
            }),
            FollowerAccess::ReadOnly(reason) => Err(Ineligible::NotWritable(format!("{reason:?}"))),
        }
    }

    pub fn lease_repository(&self) -> LeaseRepository {
        LeaseRepository::new(self.db.clone())
    }

    pub fn lease_service(&self, owner: LeaseOwner) -> LeaseService {
        LeaseService::new(self.lease_repository(), owner)
    }

    /// WSL 使用信号的 launch-history 一半（§3.2 第 3 条）：经 follower 只读获取。
    pub fn wsl_launch_history(&self) -> Result<bool, String> {
        self.db
            .follower_read(|reader| {
                reader.query_row(
                    "SELECT EXISTS (SELECT 1 FROM launch_history WHERE runtime_kind = 'wsl')",
                    [],
                    |row| row.get::<_, bool>(0),
                )
            })
            .map_err(|error| error.to_string())
    }
}
