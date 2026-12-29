//! 本机恢复绑定只在后端使用，不把账号目录或本机程序路径传给历史列表客户端。
use super::*;

#[derive(Default, Debug, PartialEq)]
pub(crate) struct LauncherBinding {
    pub command: Option<String>,
    pub root: Option<String>,
}

impl HistoryRepository {
    fn supports_snapshot(&self) -> bool {
        self.db
            .follower_status()
            .is_none_or(|status| status.schema_version >= 59)
    }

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

    /// UI 可能已插入同一 resume id 的空行。只取已有绑定，且不让一次失败覆盖源会话。
    pub(crate) fn local_launcher(
        &self,
        cli: &str,
        resume: &str,
    ) -> Result<Option<LauncherBinding>, String> {
        self.db.read(|db| {
            db.query_row(
                "SELECT launcher_command, transcript_root FROM launch_history
                 WHERE cli_tool = ?1 AND runtime_kind = 'local'
                   AND (resume_session_id = ?2 OR claude_session_id = ?2)
                   AND launch_status IS NULL
                   AND (launcher_command IS NOT NULL OR transcript_root IS NOT NULL)
                 ORDER BY transcript_root IS NOT NULL DESC, id ASC LIMIT 1",
                [cli, resume],
                |row| {
                    Ok(LauncherBinding {
                        command: row.get(0)?,
                        root: row.get(1)?,
                    })
                },
            )
            .optional()
            .map_err(|e| e.to_string())
        })
    }

    pub(crate) fn record_local_launcher(
        &self,
        launch: &str,
        pty: &str,
        cli: &str,
        command: &str,
        resume: Option<&str>,
    ) -> Result<bool, String> {
        self.db.write(|db| {
            db.execute(
                "UPDATE launch_history SET launcher_command = ?4, pty_session_id = ?2,
                    resume_session_id = CASE WHEN resume_source IS NULL THEN COALESCE(resume_session_id, ?5)
                                             ELSE resume_session_id END
                 WHERE project_id = ?1 AND (pty_session_id IS NULL OR pty_session_id = ?2)
                   AND cli_tool = ?3 AND runtime_kind = 'local'",
                rusqlite::params![launch, pty, cli, command, resume],
            ).map(|n| n > 0).map_err(|e| e.to_string())
        })
    }

    /// 每个工具事件都会经过这里。已有根时不重开写事务，旧版 follower 仍能解码 hook。
    pub(crate) fn hook_source(&self, pty: &str) -> Result<Option<(String, bool)>, String> {
        if self
            .db
            .follower_status()
            .is_some_and(|status| status.schema_version < 57)
        {
            return self
                .find_by_pty_session_id(pty)
                .map(|record| record.map(|r| (r.cli_tool, false)));
        }
        self.db.read(|db| {
            db.query_row(
                "SELECT cli_tool, cli_tool = 'claude' AND runtime_kind = 'local' AND transcript_root IS NULL
                 FROM launch_history WHERE pty_session_id = ?1 ORDER BY launched_at DESC LIMIT 1",
                [pty], |row| Ok((row.get(0)?, row.get(1)?)),
            ).optional().map_err(|e| e.to_string())
        })
    }

    pub(crate) fn note_claude_root(
        &self,
        pty: &str,
        resume: &str,
        root: &str,
    ) -> Result<(), String> {
        self.db.write(|db| {
            db.execute(
                "UPDATE launch_history SET transcript_root = ?3
                 WHERE pty_session_id = ?1 AND cli_tool = 'claude' AND runtime_kind = 'local'
                   AND COALESCE(resume_session_id, claude_session_id, ?2) = ?2 AND transcript_root IS NULL",
                [pty, resume, root],
            ).map(|_| ()).map_err(|e| e.to_string())
        })
    }

    /// 预检被拒时根本没有 PTY，后台恢复和编排可能还没建行。不能标坏源会话。
    pub(crate) fn record_preflight_failure(
        &self,
        launch: &str,
        project: &str,
        resume: &str,
    ) -> Result<(), String> {
        let name = std::path::Path::new(project)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(project);
        let reason =
            format!("resumeLaunchFailed: resumeId={resume}, matchedPattern=transcript-missing");
        self.db.write(|db| {
            db.execute(
                "INSERT INTO launch_history (project_id, project_name, project_path, launched_at,
                   cli_tool, runtime_kind, resume_session_id, launch_status, failure_reason)
                 VALUES (?1, ?2, ?3, ?4, 'claude', 'local', ?5, ?6, ?7)
                 ON CONFLICT(project_id) DO UPDATE SET launch_status = excluded.launch_status,
                    failure_reason = excluded.failure_reason,
                    resume_session_id = COALESCE(launch_history.resume_session_id, excluded.resume_session_id)
                 WHERE launch_history.pty_session_id IS NULL AND launch_history.cli_tool = 'claude'
                    AND launch_history.runtime_kind = 'local'",
                rusqlite::params![launch, name, project, Utc::now().to_rfc3339(), resume, LAUNCH_STATUS_FAILED, reason],
            ).map(|_| ()).map_err(|e| e.to_string())
        })
    }
}
