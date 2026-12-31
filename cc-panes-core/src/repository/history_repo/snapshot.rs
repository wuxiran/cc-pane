//! 启动快照只在后端读写：配置指纹，不含账号目录或本机程序路径。
use super::*;

impl HistoryRepository {
    fn supports_snapshot(&self) -> bool {
        self.db
            .follower_status()
            .is_none_or(|status| status.schema_version >= 59)
    }

    /// 只写第一次：同一启动行已有快照时保留原值。行还没建好时返回 `false`，调用方可稍后重试。
    pub(crate) fn record_snapshot(
        &self,
        launch: &str,
        pty: &str,
        snapshot: &str,
    ) -> Result<bool, String> {
        if !self.supports_snapshot() {
            return Ok(true);
        }
        self.db.write(|db| {
            db.execute(
                "UPDATE launch_history SET launch_snapshot=COALESCE(launch_snapshot,?3)
             WHERE project_id=?1 AND (pty_session_id=?2 OR pty_session_id IS NULL)",
                [launch, pty, snapshot],
            )
            .map(|n| n == 1)
            .map_err(|e| e.to_string())
        })
    }

    pub(crate) fn launch_snapshot(
        &self,
        launch: &str,
    ) -> Result<Option<serde_json::Value>, String> {
        if !self.supports_snapshot() {
            return Ok(None);
        }
        self.db.read(|db| {
            let value = db
                .query_row(
                    "SELECT launch_snapshot FROM launch_history WHERE project_id=?1",
                    [launch],
                    |row| row.get::<_, Option<String>>(0),
                )
                .optional()
                .map_err(|e| e.to_string())?
                .flatten();
            value
                .map(|raw| serde_json::from_str(&raw).map_err(|e| e.to_string()))
                .transpose()
        })
    }
}
