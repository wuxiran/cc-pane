use crate::repository::{Database, TxOutcome};
use crate::services::{should_replace_source, should_retain_incoming};
use crate::utils::simplify_opt_path_str;
use chrono::Utc;
use rusqlite::OptionalExtension;
use rusqlite::TransactionBehavior;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use tracing::error;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LaunchRecord {
    pub id: i64,
    pub project_id: String,
    pub project_name: String,
    pub project_path: String,
    pub launched_at: String,
    pub pty_session_id: Option<String>,
    pub resume_session_id: Option<String>,
    pub cli_tool: String,
    pub runtime_kind: String,
    pub wsl_distro: Option<String>,
    pub last_prompt: Option<String>,
    pub workspace_name: Option<String>,
    pub workspace_path: Option<String>,
    pub launch_cwd: Option<String>,
    pub provider_id: Option<String>,
    /// 这次启动实际用的供应商账号（NULL = 旧数据 / 原生启动，恢复时走供应商默认账号）
    #[serde(default)]
    pub provider_account_id: Option<String>,
    pub model_id: Option<String>,
    pub provider_selection: Option<String>,
    pub launch_profile_id: Option<String>,
    pub workspace_snapshot_id: Option<String>,
    /// resume id 的来源：issued / osc-title / backfill / rescue / manual（NULL = 旧数据）
    pub resume_source: Option<String>,
    /// 启动结果：`failed` = 进程起了但 CLI 没跑起来（NULL = 正常 / 旧数据，不等于成功）
    pub launch_status: Option<String>,
    /// `launch_status = failed` 时的原因码（如 `native-cli-missing`）
    pub failure_reason: Option<String>,
}

/// `launch_status` 的取值：只有一个，缺省（NULL）表示「没记录到失败」。
pub const LAUNCH_STATUS_FAILED: &str = "failed";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionStartedUpsertResult {
    pub record_id: i64,
    pub resume_session_id: String,
    pub resume_source: Option<String>,
}

/// launch_history 查询列清单（与 [`map_launch_record`] 严格对应，新增列必须两处同步）
const LAUNCH_RECORD_COLUMNS: &str = "
    id,
    project_id,
    project_name,
    project_path,
    launched_at,
    pty_session_id,
    COALESCE(resume_session_id, claude_session_id) AS resume_session_id,
    COALESCE(cli_tool, 'none') AS cli_tool,
    COALESCE(runtime_kind, 'local') AS runtime_kind,
    wsl_distro,
    last_prompt,
    workspace_name,
    workspace_path,
    launch_cwd,
    provider_id,
    model_id,
    provider_selection,
    launch_profile_id,
    COALESCE(workspace_snapshot_id, workspace_session_id) AS workspace_snapshot_id,
    resume_source,
    launch_status,
    failure_reason,
    provider_account_id";

fn map_launch_record(row: &rusqlite::Row<'_>) -> rusqlite::Result<LaunchRecord> {
    Ok(LaunchRecord {
        id: row.get(0)?,
        project_id: row.get(1)?,
        project_name: row.get(2)?,
        project_path: row.get(3)?,
        launched_at: row.get(4)?,
        pty_session_id: row.get(5)?,
        resume_session_id: row.get(6)?,
        cli_tool: row.get(7)?,
        runtime_kind: row.get(8)?,
        wsl_distro: row.get(9)?,
        last_prompt: row.get(10)?,
        workspace_name: row.get(11)?,
        workspace_path: row.get(12)?,
        launch_cwd: row.get(13)?,
        provider_id: row.get(14)?,
        model_id: row.get(15)?,
        provider_selection: row.get(16)?,
        launch_profile_id: row.get(17)?,
        workspace_snapshot_id: row.get(18)?,
        resume_source: row.get(19)?,
        launch_status: row.get(20)?,
        failure_reason: row.get(21)?,
        provider_account_id: row.get(22)?,
    })
}

pub struct HistoryRepository {
    db: Arc<Database>,
}

impl HistoryRepository {
    pub fn new(db: Arc<Database>) -> Self {
        Self { db }
    }

    /// 添加启动记录，返回新记录的 ID
    #[allow(clippy::too_many_arguments)]
    pub fn add(
        &self,
        project_id: &str,
        project_name: &str,
        project_path: &str,
        cli_tool: &str,
        runtime_kind: &str,
        wsl_distro: Option<&str>,
        workspace_name: Option<&str>,
        workspace_path: Option<&str>,
        launch_cwd: Option<&str>,
        provider_id: Option<&str>,
        provider_account_id: Option<&str>,
        model_id: Option<&str>,
        provider_selection: Option<&str>,
        launch_profile_id: Option<&str>,
        workspace_snapshot_id: Option<&str>,
    ) -> Result<i64, String> {
        self.db.write(|conn| {
            let now = Utc::now().to_rfc3339();
            // 入库防线：即使上游漏网也不落 `\\?\` 脏数据（docs/35-unc-path-contamination.md）
            let workspace_path = simplify_opt_path_str(workspace_path);
            let launch_cwd = simplify_opt_path_str(launch_cwd);

            conn.execute(
                "INSERT INTO launch_history (
                    project_id, project_name, project_path, launched_at,
                    cli_tool, runtime_kind, wsl_distro, workspace_name, workspace_path, launch_cwd, provider_id, model_id, provider_selection, launch_profile_id, workspace_session_id, workspace_snapshot_id, provider_account_id
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)",
                rusqlite::params![
                    project_id,
                    project_name,
                    project_path,
                    &now,
                    cli_tool,
                    runtime_kind,
                    wsl_distro,
                    workspace_name,
                    workspace_path,
                    launch_cwd,
                    provider_id,
                    model_id,
                    provider_selection,
                    launch_profile_id,
                    workspace_snapshot_id,
                    workspace_snapshot_id,
                    provider_account_id
                ],
            )
            .map_err(|e| {
                error!(table = "launch_history", project_id = %project_id, err = %e, "SQL insert failed");
                e.to_string()
            })?;

            Ok(conn.last_insert_rowid())
        })
    }

    /// 添加启动记录并立刻填上 `pty_session_id`。
    ///
    /// 用于 MCP `launch_task` 这种"由后端在 in-process 创建 PTY 后立即落 history"
    /// 的场景：先有 pty_session_id，再有 hook 上报的 resume_session_id。和
    /// [`Self::add`] 相比唯一区别是写入时就把 pty_session_id 设上，避免后续
    /// `find_by_launch_id` 在 hook 未到达前返回 `pty_session_id = NULL`。
    #[allow(clippy::too_many_arguments)]
    pub fn add_with_pty_session(
        &self,
        project_id: &str,
        project_name: &str,
        project_path: &str,
        pty_session_id: &str,
        cli_tool: &str,
        runtime_kind: &str,
        wsl_distro: Option<&str>,
        workspace_name: Option<&str>,
        workspace_path: Option<&str>,
        launch_cwd: Option<&str>,
        provider_id: Option<&str>,
        provider_account_id: Option<&str>,
        model_id: Option<&str>,
        provider_selection: Option<&str>,
        launch_profile_id: Option<&str>,
        workspace_snapshot_id: Option<&str>,
    ) -> Result<i64, String> {
        self.db.write(|conn| {
            let now = Utc::now().to_rfc3339();
            // 入库防线：同 `add`
            let workspace_path = simplify_opt_path_str(workspace_path);
            let launch_cwd = simplify_opt_path_str(launch_cwd);

            conn.execute(
                "INSERT INTO launch_history (
                    project_id, project_name, project_path, launched_at,
                    pty_session_id,
                    cli_tool, runtime_kind, wsl_distro, workspace_name, workspace_path, launch_cwd, provider_id, model_id, provider_selection, launch_profile_id, workspace_session_id, workspace_snapshot_id, provider_account_id
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18)",
                rusqlite::params![
                    project_id,
                    project_name,
                    project_path,
                    &now,
                    pty_session_id,
                    cli_tool,
                    runtime_kind,
                    wsl_distro,
                    workspace_name,
                    workspace_path,
                    launch_cwd,
                    provider_id,
                    model_id,
                    provider_selection,
                    launch_profile_id,
                    workspace_snapshot_id,
                    workspace_snapshot_id,
                    provider_account_id
                ],
            )
            .map_err(|e| {
                error!(table = "launch_history", project_id = %project_id, err = %e, "SQL insert (with pty_session_id) failed");
                e.to_string()
            })?;

            Ok(conn.last_insert_rowid())
        })
    }

    /// 获取最近的启动记录
    pub fn list(&self, limit: usize) -> Result<Vec<LaunchRecord>, String> {
        self.db.read(|conn| {
            let mut stmt = conn
                .prepare(&format!(
                    "SELECT {LAUNCH_RECORD_COLUMNS}
                     FROM launch_history
                     ORDER BY launched_at DESC
                     LIMIT ?1"
                ))
                .map_err(|e| {
                    error!(table = "launch_history", err = %e, "SQL prepare failed");
                    e.to_string()
                })?;

            let records = stmt
                .query_map([limit], map_launch_record)
                .map_err(|e| {
                    error!(table = "launch_history", err = %e, "SQL query_map failed");
                    e.to_string()
                })?
                .filter_map(|r| r.ok())
                .collect();

            Ok(records)
        })
    }

    /// 按项目路径获取启动记录（SQL 层过滤，路径大小写不敏感 + 正反斜杠统一比较）
    pub fn list_by_project(
        &self,
        project_path: &str,
        limit: usize,
    ) -> Result<Vec<LaunchRecord>, String> {
        self.db.read(|conn| {
            // 在 SQL 中用 REPLACE + LOWER 做路径规范化比较
            let mut stmt = conn
                .prepare(&format!(
                    "SELECT {LAUNCH_RECORD_COLUMNS}
                     FROM launch_history
                     WHERE LOWER(REPLACE(project_path, '\\', '/')) = LOWER(REPLACE(?1, '\\', '/'))
                     ORDER BY launched_at DESC LIMIT ?2"
                ))
                .map_err(|e| {
                    error!(table = "launch_history", err = %e, "SQL prepare (list_by_project) failed");
                    e.to_string()
                })?;

            let records = stmt
                .query_map(rusqlite::params![project_path, limit], map_launch_record)
                .map_err(|e| {
                    error!(table = "launch_history", err = %e, "SQL query_map (list_by_project) failed");
                    e.to_string()
                })?
                .filter_map(|r| r.ok())
                .collect();

            Ok(records)
        })
    }

    /// 更新启动记录的 Claude Session ID
    pub fn update_session_id(&self, id: i64, resume_session_id: &str) -> Result<(), String> {
        self.db.write(|conn| {
            conn.execute(
                "UPDATE launch_history SET resume_session_id = ?1 WHERE id = ?2",
                rusqlite::params![resume_session_id, id],
            )
            .map_err(|e| {
                error!(table = "launch_history", id = %id, err = %e, "SQL update_session_id failed");
                e.to_string()
            })?;
            Ok(())
        })
    }

    /// 标记 resume id 的来源（issued / osc-title / backfill / rescue / manual）
    pub fn update_resume_source(&self, id: i64, source: &str) -> Result<(), String> {
        self.db.write(|conn| {
            conn.execute(
                "UPDATE launch_history SET resume_source = ?1 WHERE id = ?2",
                rusqlite::params![source, id],
            )
            .map_err(|e| {
                error!(table = "launch_history", id = %id, err = %e, "SQL update_resume_source failed");
                e.to_string()
            })?;
            Ok(())
        })
    }

    /// 按 pty_session_id 写入 resume id 及其来源（OSC 标题捕获等确定性通道使用）。
    /// 返回命中的记录 id；无匹配记录返回 None。
    pub fn update_resume_session_with_source_by_pty(
        &self,
        pty_session_id: &str,
        resume_session_id: &str,
        source: &str,
    ) -> Result<Option<SessionStartedUpsertResult>, String> {
        self.db.write_tx_outcome(TransactionBehavior::Deferred, |tx| {
            let existing = tx
                .query_row(
                    "SELECT id, resume_session_id, resume_source
                       FROM launch_history
                      WHERE pty_session_id = ?1
                      ORDER BY launched_at DESC, id DESC
                      LIMIT 1",
                    rusqlite::params![pty_session_id],
                    |row| {
                        Ok((
                            row.get::<_, i64>(0)?,
                            row.get::<_, Option<String>>(1)?,
                            row.get::<_, Option<String>>(2)?,
                        ))
                    },
                )
                .optional()
                .map_err(|e| {
                    error!(table = "launch_history", pty_session_id = %pty_session_id, err = %e, "SQL query resume binding failed");
                    e.to_string()
                })?;
            let Some((id, existing_resume_id, existing_source)) = existing else {
                return Ok(TxOutcome::Rollback(None));
            };

            let retain_incoming = should_retain_incoming(
                existing_source.as_deref(),
                existing_resume_id.as_deref(),
                source,
                resume_session_id,
            );
            let selected_resume_id = if retain_incoming {
                resume_session_id.to_string()
            } else {
                existing_resume_id.unwrap_or_default()
            };
            let selected_resume_source = if retain_incoming {
                Some(source.to_string())
            } else {
                existing_source
            };
            if retain_incoming {
                tx.execute(
                    "UPDATE launch_history
                        SET resume_session_id = ?1, resume_source = ?2
                      WHERE id = ?3",
                    rusqlite::params![resume_session_id, source, id],
                )
                .map_err(|e| {
                    error!(table = "launch_history", pty_session_id = %pty_session_id, err = %e, "SQL update_resume_session_with_source_by_pty failed");
                    e.to_string()
                })?;
            }
            Ok(TxOutcome::Commit(Some(SessionStartedUpsertResult {
                record_id: id,
                resume_session_id: selected_resume_id,
                resume_source: selected_resume_source,
            })))
        })
    }

    /// 将创建完成的 PTY 精确归属到对应 launch 记录。CLI 必须匹配，避免并发启动或
    /// 错误事件把 Codex PTY 绑定到 Claude 记录。
    ///
    /// 同步把 `provider_id` / `model_id` 一起 UPDATE：这两列会被后端 usage 服务
    /// 用于在 `provider_window_for_request` 里查 Provider 的 `contextWindowTokens`，
    /// 漏写任何一列都会让状态栏 Ctx 段永远 `WINDOW_UNKNOWN`。
    ///
    /// `provider_account_id` 是后端解析出的「实际用的账号」。传 None（旧 daemon 不回这个
    /// 字段、或原生启动）时保留行里已有的值——那是启动时请求的账号。
    pub fn bind_pty_session(
        &self,
        launch_id: &str,
        pty_session_id: &str,
        cli_tool: &str,
        model_id: Option<&str>,
        provider_id: Option<&str>,
        provider_account_id: Option<&str>,
    ) -> Result<Option<i64>, String> {
        self.db.write(|conn| {
            let affected = conn
                .execute(
                    "UPDATE launch_history
                     SET pty_session_id = ?1, model_id = ?4, provider_id = ?5,
                         provider_account_id = COALESCE(?6, provider_account_id)
                     WHERE id = (
                         SELECT id FROM launch_history
                         WHERE project_id = ?2 AND cli_tool = ?3
                           AND (pty_session_id IS NULL OR pty_session_id = ?1)
                         ORDER BY launched_at DESC LIMIT 1
                     )",
                    rusqlite::params![
                        pty_session_id,
                        launch_id,
                        cli_tool,
                        model_id,
                        provider_id,
                        provider_account_id
                    ],
                )
                .map_err(|e| {
                    error!(table = "launch_history", launch_id = %launch_id, pty_session_id = %pty_session_id, cli_tool = %cli_tool, err = %e, "SQL bind_pty_session failed");
                    e.to_string()
                })?;
            if affected == 0 {
                return Ok(None);
            }
            let id = conn
                .query_row(
                    "SELECT id FROM launch_history
                     WHERE project_id = ?1 AND pty_session_id = ?2 AND cli_tool = ?3
                     ORDER BY launched_at DESC LIMIT 1",
                    rusqlite::params![launch_id, pty_session_id, cli_tool],
                    |row| row.get(0),
                )
                .map_err(|e| {
                    error!(table = "launch_history", launch_id = %launch_id, pty_session_id = %pty_session_id, err = %e, "SQL query bound PTY record failed");
                    e.to_string()
                })?;
            Ok(Some(id))
        })
    }

    /// SessionStart hook 回报会话启动（来源 `hook`）。只返回命中的记录 id，见
    /// [`Self::update_session_started_with_result`]。
    #[allow(clippy::too_many_arguments)]
    pub fn update_session_started(
        &self,
        launch_id: &str,
        pty_session_id: &str,
        resume_session_id: &str,
        cli_tool: &str,
        runtime_kind: &str,
        wsl_distro: Option<&str>,
        launch_cwd: Option<&str>,
    ) -> Result<Option<i64>, String> {
        self.update_session_started_with_result(
            launch_id,
            pty_session_id,
            resume_session_id,
            cli_tool,
            runtime_kind,
            wsl_distro,
            launch_cwd,
        )
        .map(|result| result.map(|result| result.record_id))
    }

    /// SessionStart hook 回报会话启动（来源 `hook`，优先级 35）。
    ///
    /// PTY / CLI / 运行时 / cwd 等元数据照常更新；resume id 按来源优先级取舍
    /// （[`should_replace_source`]：`manual` 不被 hook 覆盖，扫描 / 补救类来源被覆盖，同来源
    /// 刷新）。返回**落库后**的 resume id 与来源，调用方广播时用它，而不是请求里的值。
    #[allow(clippy::too_many_arguments)]
    pub fn update_session_started_with_result(
        &self,
        launch_id: &str,
        pty_session_id: &str,
        resume_session_id: &str,
        cli_tool: &str,
        runtime_kind: &str,
        wsl_distro: Option<&str>,
        launch_cwd: Option<&str>,
    ) -> Result<Option<SessionStartedUpsertResult>, String> {
        const SOURCE: &str = "hook";
        self.db.write_tx_outcome(TransactionBehavior::Deferred, |tx| {
            // 入库防线：hook 上报的 cwd 曾是 `\\?\` 污染的主要来源
            let launch_cwd = simplify_opt_path_str(launch_cwd);
            let existing = tx
                .query_row(
                    "SELECT id, resume_session_id, resume_source
                       FROM launch_history
                      WHERE project_id = ?1
                      ORDER BY launched_at DESC, id DESC
                      LIMIT 1",
                    rusqlite::params![launch_id],
                    |row| {
                        Ok((
                            row.get::<_, i64>(0)?,
                            row.get::<_, Option<String>>(1)?,
                            row.get::<_, Option<String>>(2)?,
                        ))
                    },
                )
                .optional()
                .map_err(|e| {
                    error!(table = "launch_history", launch_id = %launch_id, err = %e, "SQL update_session_started lookup failed");
                    e.to_string()
                })?;
            let Some((id, existing_resume, existing_source)) = existing else {
                return Ok(TxOutcome::Rollback(None));
            };

            let replace = should_replace_source(existing_source.as_deref(), SOURCE);
            if replace {
                tx.execute(
                    "UPDATE launch_history
                     SET pty_session_id = ?1,
                         resume_session_id = ?2,
                         cli_tool = ?3,
                         runtime_kind = ?4,
                         wsl_distro = COALESCE(?5, wsl_distro),
                         launch_cwd = COALESCE(?6, launch_cwd),
                         resume_source = ?7
                     WHERE project_id = ?8",
                    rusqlite::params![
                        pty_session_id,
                        resume_session_id,
                        cli_tool,
                        runtime_kind,
                        wsl_distro,
                        launch_cwd,
                        SOURCE,
                        launch_id
                    ],
                )
            } else {
                tx.execute(
                    "UPDATE launch_history
                     SET pty_session_id = ?1,
                         cli_tool = ?2,
                         runtime_kind = ?3,
                         wsl_distro = COALESCE(?4, wsl_distro),
                         launch_cwd = COALESCE(?5, launch_cwd)
                     WHERE project_id = ?6",
                    rusqlite::params![
                        pty_session_id,
                        cli_tool,
                        runtime_kind,
                        wsl_distro,
                        launch_cwd,
                        launch_id
                    ],
                )
            }
            .map_err(|e| {
                error!(table = "launch_history", launch_id = %launch_id, err = %e, "SQL update_session_started failed");
                e.to_string()
            })?;

            Ok(TxOutcome::Commit(Some(if replace {
                SessionStartedUpsertResult {
                    record_id: id,
                    resume_session_id: resume_session_id.to_string(),
                    resume_source: Some(SOURCE.to_string()),
                }
            } else {
                SessionStartedUpsertResult {
                    record_id: id,
                    resume_session_id: existing_resume.unwrap_or_default(),
                    resume_source: existing_source,
                }
            })))
        })
    }

    /// Clear the identity of a Claude session after `/clear` without treating
    /// it as a PTY exit. The old identity is part of the CAS predicate so a
    /// delayed hook cannot erase a newer SessionStart identity.
    pub fn clear_session_identity_by_pty_if_matches(
        &self,
        pty_session_id: &str,
        old_resume_session_id: &str,
    ) -> Result<Option<i64>, String> {
        self.db.write(|conn| {
            let affected = conn
                .execute(
                    "UPDATE launch_history
                     SET resume_session_id = NULL,
                         claude_session_id = NULL,
                         resume_source = 'clear-tombstone:' || ?2
                     WHERE pty_session_id = ?1
                       AND (?2 <> '')
                       AND (resume_session_id = ?2
                            OR (resume_session_id IS NULL AND claude_session_id = ?2))",
                    rusqlite::params![pty_session_id, old_resume_session_id],
                )
                .map_err(|e| {
                    error!(
                        table = "launch_history",
                        pty_session_id = %pty_session_id,
                        err = %e,
                        "SQL clear_session_identity_by_pty_if_matches failed"
                    );
                    e.to_string()
                })?;
            if affected == 0 {
                return Ok(None);
            }
            conn.query_row(
                "SELECT id FROM launch_history WHERE pty_session_id = ?1 ORDER BY launched_at DESC LIMIT 1",
                rusqlite::params![pty_session_id],
                |row| row.get(0),
            )
            .map(Some)
            .map_err(|e| e.to_string())
        })
    }

    /// 把一次启动记成失败，并撤回预发（issued）的 resume id。
    ///
    /// 场景：WSL 内没有原生 CLI，脚本 `exit 127`——进程起过、PTY 有过、但对话从未存在。
    /// 发号事件与失败事件谁先落库不确定（发号绑定带最长 12 s 重试窗），所以这里不走
    /// 「先有 id 再 CAS 清除」，而是：有 issued id 时无论当前列是 NULL 还是等于它，都写
    /// `clear-tombstone:<issued>`——`should_retain_incoming` 认墓碑，晚到的同 id 绑定会被拒。
    /// 当前列已是**别的** id（CLI 自己报了真实会话）则不动身份，只记状态。
    /// 返回命中的记录 id；该 PTY 还没有行时返回 None（调用方可短暂重试）。
    pub fn mark_launch_failed_by_pty(
        &self,
        pty_session_id: &str,
        failure_reason: &str,
        issued_resume_session_id: Option<&str>,
    ) -> Result<Option<i64>, String> {
        self.db.write_tx_outcome(TransactionBehavior::Deferred, |tx| {
            let affected = tx
                .execute(
                    "UPDATE launch_history
                     SET launch_status = ?2,
                         failure_reason = ?3
                     WHERE pty_session_id = ?1",
                    rusqlite::params![pty_session_id, LAUNCH_STATUS_FAILED, failure_reason],
                )
                .map_err(|e| {
                    error!(
                        table = "launch_history",
                        pty_session_id = %pty_session_id,
                        err = %e,
                        "SQL mark_launch_failed_by_pty failed"
                    );
                    e.to_string()
                })?;
            if affected == 0 {
                return Ok(TxOutcome::Rollback(None));
            }
            if let Some(issued) = issued_resume_session_id.filter(|value| !value.is_empty()) {
                tx.execute(
                    "UPDATE launch_history
                     SET resume_session_id = NULL,
                         claude_session_id = NULL,
                         resume_source = 'clear-tombstone:' || ?2
                     WHERE pty_session_id = ?1
                       AND (resume_session_id IS NULL OR resume_session_id = ?2)
                       AND (claude_session_id IS NULL OR claude_session_id = ?2)",
                    rusqlite::params![pty_session_id, issued],
                )
                .map_err(|e| {
                    error!(
                        table = "launch_history",
                        pty_session_id = %pty_session_id,
                        err = %e,
                        "SQL mark_launch_failed_by_pty (tombstone) failed"
                    );
                    e.to_string()
                })?;
            }
            let id: i64 = tx
                .query_row(
                    "SELECT id FROM launch_history WHERE pty_session_id = ?1 ORDER BY launched_at DESC LIMIT 1",
                    rusqlite::params![pty_session_id],
                    |row| row.get(0),
                )
                .map_err(|e| e.to_string())?;
            Ok(TxOutcome::Commit(Some(id)))
        })
    }

    /// 按 PTY 补写 `wsl_distro`，只填空值（请求没带 distro、后端回退到默认发行版的情形）。
    /// 已有值不覆盖：用户显式选的发行版比事后推断的可信。无匹配行返回 None。
    pub fn fill_wsl_distro_by_pty_if_null(
        &self,
        pty_session_id: &str,
        wsl_distro: &str,
    ) -> Result<Option<i64>, String> {
        let wsl_distro = wsl_distro.trim();
        if wsl_distro.is_empty() {
            return Ok(None);
        }
        self.db.write(|conn| {
            conn.execute(
                "UPDATE launch_history
                 SET wsl_distro = ?2
                 WHERE pty_session_id = ?1
                   AND (wsl_distro IS NULL OR wsl_distro = '')",
                rusqlite::params![pty_session_id, wsl_distro],
            )
            .map_err(|e| {
                error!(
                    table = "launch_history",
                    pty_session_id = %pty_session_id,
                    err = %e,
                    "SQL fill_wsl_distro_by_pty_if_null failed"
                );
                e.to_string()
            })?;
            conn.query_row(
                "SELECT id FROM launch_history WHERE pty_session_id = ?1 ORDER BY launched_at DESC LIMIT 1",
                rusqlite::params![pty_session_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| e.to_string())
        })
    }

    /// 回填会话启动信息（upsert）：先按 project_id UPDATE（同 update_session_started）；
    /// 若无匹配记录（GUI 经 TabBar 新建等路径从未 INSERT 过 launch_history），则 INSERT
    /// 一条带 pty + resume 的完整记录，使这类会话也能在 reload 时 `codex resume`。
    /// 与 update_session_started 不同：本方法保证落库（返回命中或新建的记录 id）。
    #[allow(clippy::too_many_arguments)]
    pub fn upsert_session_started(
        &self,
        launch_id: &str,
        pty_session_id: &str,
        resume_session_id: &str,
        cli_tool: &str,
        runtime_kind: &str,
        wsl_distro: Option<&str>,
        launch_cwd: Option<&str>,
        project_path: &str,
        project_name: &str,
        workspace_path: Option<&str>,
    ) -> Result<i64, String> {
        self.upsert_session_started_inner(
            launch_id,
            pty_session_id,
            resume_session_id,
            cli_tool,
            runtime_kind,
            wsl_distro,
            launch_cwd,
            project_path,
            project_name,
            workspace_path,
            None,
        )
        .map(|result| result.record_id)
    }

    /// Source-aware variant used by deterministic identity and backfill writers.
    /// PTY ownership, CLI compatibility and source arbitration are committed together.
    #[allow(clippy::too_many_arguments)]
    pub fn upsert_session_started_with_source(
        &self,
        launch_id: &str,
        pty_session_id: &str,
        resume_session_id: &str,
        cli_tool: &str,
        runtime_kind: &str,
        wsl_distro: Option<&str>,
        launch_cwd: Option<&str>,
        project_path: &str,
        project_name: &str,
        workspace_path: Option<&str>,
        resume_source: &str,
    ) -> Result<SessionStartedUpsertResult, String> {
        self.upsert_session_started_inner(
            launch_id,
            pty_session_id,
            resume_session_id,
            cli_tool,
            runtime_kind,
            wsl_distro,
            launch_cwd,
            project_path,
            project_name,
            workspace_path,
            Some(resume_source),
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn upsert_session_started_inner(
        &self,
        launch_id: &str,
        pty_session_id: &str,
        resume_session_id: &str,
        cli_tool: &str,
        runtime_kind: &str,
        wsl_distro: Option<&str>,
        launch_cwd: Option<&str>,
        project_path: &str,
        project_name: &str,
        workspace_path: Option<&str>,
        resume_source: Option<&str>,
    ) -> Result<SessionStartedUpsertResult, String> {
        self.db.write_tx(TransactionBehavior::Deferred, |tx| {
            // 入库防线：UPDATE 与下方 INSERT 分支共用规范化后的值。
            let launch_cwd = simplify_opt_path_str(launch_cwd);
            let workspace_path = simplify_opt_path_str(workspace_path);
            let existing = tx
                .query_row(
                    "SELECT id, pty_session_id, cli_tool, resume_session_id, resume_source
                       FROM launch_history
                      WHERE project_id = ?1
                      ORDER BY launched_at DESC, id DESC
                      LIMIT 1",
                    rusqlite::params![launch_id],
                    |row| {
                        Ok((
                            row.get::<_, i64>(0)?,
                            row.get::<_, Option<String>>(1)?,
                            row.get::<_, String>(2)?,
                            row.get::<_, Option<String>>(3)?,
                            row.get::<_, Option<String>>(4)?,
                        ))
                    },
                )
                .optional()
                .map_err(|e| {
                    error!(table = "launch_history", launch_id = %launch_id, err = %e, "SQL upsert_session_started lookup failed");
                    e.to_string()
                })?;

            if let Some((id, existing_pty, existing_cli, existing_resume, existing_source)) = existing {
                if existing_pty
                    .as_deref()
                    .is_some_and(|existing| existing != pty_session_id)
                {
                    return Err(format!(
                        "launch id {launch_id} is already bound to another PTY"
                    ));
                }
                if existing_cli != "none" && cli_tool != "none" && existing_cli != cli_tool {
                    return Err(format!(
                        "launch id {launch_id} belongs to CLI {existing_cli}, not {cli_tool}"
                    ));
                }

                let stored_cli = if existing_cli == "none" && cli_tool != "none" {
                    cli_tool
                } else {
                    existing_cli.as_str()
                };
                let replace_resume = resume_source
                    .map(|incoming| {
                        should_retain_incoming(
                            existing_source.as_deref(),
                            existing_resume.as_deref(),
                            incoming,
                            resume_session_id,
                        )
                    })
                    .unwrap_or(true);
                let selected_resume_id = if replace_resume {
                    resume_session_id.to_string()
                } else {
                    existing_resume.unwrap_or_default()
                };
                let selected_resume_source = if replace_resume {
                    resume_source.map(str::to_string).or(existing_source)
                } else {
                    existing_source
                };
                if replace_resume {
                    tx.execute(
                        "UPDATE launch_history
                            SET pty_session_id = ?1,
                                resume_session_id = ?2,
                                resume_source = COALESCE(?3, resume_source),
                                cli_tool = ?4,
                                runtime_kind = ?5,
                                wsl_distro = COALESCE(?6, wsl_distro),
                                launch_cwd = COALESCE(?7, launch_cwd)
                          WHERE id = ?8",
                        rusqlite::params![
                            pty_session_id,
                            resume_session_id,
                            resume_source,
                            stored_cli,
                            runtime_kind,
                            wsl_distro,
                            launch_cwd,
                            id,
                        ],
                    )
                    .map_err(|e| {
                        error!(table = "launch_history", launch_id = %launch_id, err = %e, "SQL upsert_session_started UPDATE failed");
                        e.to_string()
                    })?;
                } else {
                    tx.execute(
                        "UPDATE launch_history
                            SET pty_session_id = ?1,
                                cli_tool = ?2,
                                runtime_kind = ?3,
                                wsl_distro = COALESCE(?4, wsl_distro),
                                launch_cwd = COALESCE(?5, launch_cwd)
                          WHERE id = ?6",
                        rusqlite::params![
                            pty_session_id,
                            stored_cli,
                            runtime_kind,
                            wsl_distro,
                            launch_cwd,
                            id,
                        ],
                    )
                    .map_err(|e| {
                        error!(table = "launch_history", launch_id = %launch_id, err = %e, "SQL upsert_session_started metadata UPDATE failed");
                        e.to_string()
                    })?;
                }
                return Ok(SessionStartedUpsertResult {
                    record_id: id,
                    resume_session_id: selected_resume_id,
                    resume_source: selected_resume_source,
                });
            }

            // 无匹配记录：该会话从未写过 launch_history（GUI TabBar 新建等路径）。
            // INSERT 一条带 pty + resume 的记录，让 reload 能恢复。
            let now = Utc::now().to_rfc3339();
            tx.execute(
                "INSERT INTO launch_history (
                    project_id, project_name, project_path, launched_at,
                    pty_session_id, resume_session_id, resume_source, cli_tool, runtime_kind, wsl_distro, workspace_path, launch_cwd
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
                rusqlite::params![
                    launch_id,
                    project_name,
                    project_path,
                    &now,
                    pty_session_id,
                    resume_session_id,
                    resume_source,
                    cli_tool,
                    runtime_kind,
                    wsl_distro,
                    workspace_path,
                    launch_cwd
                ],
            )
            .map_err(|e| {
                error!(table = "launch_history", launch_id = %launch_id, err = %e, "SQL upsert_session_started INSERT failed");
                e.to_string()
            })?;
            let id = tx.last_insert_rowid();
            Ok(SessionStartedUpsertResult {
                record_id: id,
                resume_session_id: resume_session_id.to_string(),
                resume_source: resume_source.map(str::to_string),
            })
        })
    }

    /// 更新启动记录的最后 Prompt
    pub fn update_last_prompt(&self, id: i64, last_prompt: &str) -> Result<(), String> {
        self.db.write(|conn| {
            conn.execute(
                "UPDATE launch_history SET last_prompt = ?1 WHERE id = ?2",
                rusqlite::params![last_prompt, id],
            )
            .map_err(|e| {
                error!(table = "launch_history", id = %id, err = %e, "SQL update_last_prompt failed");
                e.to_string()
            })?;
            Ok(())
        })
    }

    pub fn update_last_prompt_by_pty_session_id(
        &self,
        pty_session_id: &str,
        last_prompt: &str,
    ) -> Result<Option<i64>, String> {
        self.db.write(|conn| {
            let affected = conn
                .execute(
                    "UPDATE launch_history SET last_prompt = ?1 WHERE pty_session_id = ?2",
                    rusqlite::params![last_prompt, pty_session_id],
                )
                .map_err(|e| {
                    error!(table = "launch_history", pty_session_id = %pty_session_id, err = %e, "SQL update_last_prompt_by_pty_session_id failed");
                    e.to_string()
                })?;
            if affected == 0 {
                return Ok(None);
            }
            let id = conn
                .query_row(
                    "SELECT id FROM launch_history WHERE pty_session_id = ?1 ORDER BY launched_at DESC LIMIT 1",
                    rusqlite::params![pty_session_id],
                    |row| row.get(0),
                )
                .map_err(|e| {
                    error!(table = "launch_history", pty_session_id = %pty_session_id, err = %e, "SQL query updated prompt record failed");
                    e.to_string()
                })?;
            Ok(Some(id))
        })
    }

    pub fn find_by_pty_session_id(
        &self,
        pty_session_id: &str,
    ) -> Result<Option<LaunchRecord>, String> {
        self.db.read(|conn| {
            let mut stmt = conn
                .prepare(&format!(
                    "SELECT {LAUNCH_RECORD_COLUMNS}
                     FROM launch_history
                     WHERE pty_session_id = ?1
                     ORDER BY launched_at DESC
                     LIMIT 1"
                ))
                .map_err(|e| {
                    error!(table = "launch_history", pty_session_id = %pty_session_id, err = %e, "SQL prepare find_by_pty_session_id failed");
                    e.to_string()
                })?;

            let result = stmt.query_row(rusqlite::params![pty_session_id], map_launch_record);

            match result {
                Ok(record) => Ok(Some(record)),
                Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
                Err(e) => {
                    error!(table = "launch_history", pty_session_id = %pty_session_id, err = %e, "SQL find_by_pty_session_id failed");
                    Err(e.to_string())
                }
            }
        })
    }

    pub fn find_by_resume_session_id(
        &self,
        resume_session_id: &str,
    ) -> Result<Option<LaunchRecord>, String> {
        self.db.read(|conn| {
            let mut stmt = conn
                .prepare(&format!(
                    "SELECT {LAUNCH_RECORD_COLUMNS}
                     FROM launch_history
                     WHERE resume_session_id = ?1 OR claude_session_id = ?1
                     ORDER BY launched_at DESC
                     LIMIT 1"
                ))
                .map_err(|e| {
                    error!(table = "launch_history", resume_session_id = %resume_session_id, err = %e, "SQL prepare find_by_resume_session_id failed");
                    e.to_string()
                })?;

            let result = stmt.query_row(rusqlite::params![resume_session_id], map_launch_record);

            match result {
                Ok(record) => Ok(Some(record)),
                Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
                Err(e) => {
                    error!(table = "launch_history", resume_session_id = %resume_session_id, err = %e, "SQL find_by_resume_session_id failed");
                    Err(e.to_string())
                }
            }
        })
    }

    /// 同一个 CLI 对话名下的**全部**启动记录（续接过几次就有几条，各自绑着自己的 PTY）。
    /// 按 resume id 或捕获到的 CLI 会话 id 匹配，最新在前。
    pub fn list_by_resume_session_id(
        &self,
        resume_session_id: &str,
        limit: usize,
    ) -> Result<Vec<LaunchRecord>, String> {
        self.db.read(|conn| {
            let mut stmt = conn
                .prepare(&format!(
                    "SELECT {LAUNCH_RECORD_COLUMNS}
                     FROM launch_history
                     WHERE resume_session_id = ?1 OR claude_session_id = ?1
                     ORDER BY launched_at DESC
                     LIMIT ?2"
                ))
                .map_err(|e| {
                    error!(table = "launch_history", resume_session_id = %resume_session_id, err = %e, "SQL prepare list_by_resume_session_id failed");
                    e.to_string()
                })?;
            let records = stmt
                .query_map(
                    rusqlite::params![resume_session_id, limit as i64],
                    map_launch_record,
                )
                .map_err(|e| e.to_string())?
                .filter_map(|r| r.ok())
                .collect();
            Ok(records)
        })
    }

    pub fn find_by_launch_id(&self, launch_id: &str) -> Result<Option<LaunchRecord>, String> {
        self.db.read(|conn| {
            let mut stmt = conn
                .prepare(&format!(
                    "SELECT {LAUNCH_RECORD_COLUMNS}
                     FROM launch_history
                     WHERE project_id = ?1
                     ORDER BY launched_at DESC
                     LIMIT 1"
                ))
                .map_err(|e| {
                    error!(table = "launch_history", launch_id = %launch_id, err = %e, "SQL prepare find_by_launch_id failed");
                    e.to_string()
                })?;

            let result = stmt.query_row(rusqlite::params![launch_id], map_launch_record);

            match result {
                Ok(record) => Ok(Some(record)),
                Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
                Err(e) => {
                    error!(table = "launch_history", launch_id = %launch_id, err = %e, "SQL find_by_launch_id failed");
                    Err(e.to_string())
                }
            }
        })
    }

    /// 更新已有会话记录的时间戳，返回记录 ID（不存在则返回 None）
    pub fn touch_by_session_id(&self, resume_session_id: &str) -> Result<Option<i64>, String> {
        self.db.write(|conn| {
            let now = Utc::now().to_rfc3339();
            let affected = conn
                .execute(
                    "UPDATE launch_history SET launched_at = ?1 WHERE resume_session_id = ?2",
                    rusqlite::params![&now, resume_session_id],
                )
                .map_err(|e| {
                    error!(table = "launch_history", err = %e, "SQL touch_by_session_id update failed");
                    e.to_string()
                })?;
            if affected == 0 {
                return Ok(None);
            }
            let id: i64 = conn.query_row(
                "SELECT id FROM launch_history WHERE resume_session_id = ?1 ORDER BY launched_at DESC LIMIT 1",
                rusqlite::params![resume_session_id],
                |row| row.get(0),
            ).map_err(|e| {
                error!(table = "launch_history", err = %e, "SQL touch_by_session_id query failed");
                e.to_string()
            })?;
            Ok(Some(id))
        })
    }

    /// 删除单条启动记录
    pub fn delete_by_id(&self, id: i64) -> Result<(), String> {
        self.db.write(|conn| {
            conn.execute(
                "DELETE FROM launch_history WHERE id = ?1",
                rusqlite::params![id],
            )
            .map_err(|e| {
                error!(table = "launch_history", id = %id, err = %e, "SQL delete_by_id failed");
                e.to_string()
            })?;
            Ok(())
        })
    }

    /// 清空历史记录
    pub fn clear(&self) -> Result<(), String> {
        self.db.write(|conn| {
            conn.execute("DELETE FROM launch_history", [])
                .map_err(|e| {
                    error!(table = "launch_history", err = %e, "SQL clear failed");
                    e.to_string()
                })?;
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repo() -> HistoryRepository {
        let db = Arc::new(Database::new_in_memory().expect("in-memory db"));
        HistoryRepository::new(db)
    }

    #[test]
    fn add_with_pty_session_round_trip_via_find_by_launch_id() {
        // Critical regression test: covers the MCP `launch_task` path that
        // synchronously inserts a row keyed by `project_id = child_launch_id`
        // with `pty_session_id` already filled. A grandchild call must then
        // be able to look up its caller via `find_by_launch_id` and pull the
        // pty_session_id back out for `parent_session_id` propagation.
        let r = repo();
        let launch_id = "orch-child-1";
        let pty_session = "pty-session-abc";

        let id = r
            .add_with_pty_session(
                launch_id,
                "my-project",
                "/tmp/my-project",
                pty_session,
                "claude",
                "local",
                None,
                None,
                None,
                Some("/tmp/my-project"),
                None,
                None,
                None, // model_id
                None,
                None,
                None,
            )
            .expect("insert");
        assert!(id > 0);

        let found = r
            .find_by_launch_id(launch_id)
            .expect("find ok")
            .expect("row exists");

        assert_eq!(found.project_id, launch_id);
        assert_eq!(found.pty_session_id.as_deref(), Some(pty_session));
        assert_eq!(found.cli_tool, "claude");
        assert_eq!(found.runtime_kind, "local");
        // resume_session_id is filled later by `update_session_started`.
        assert!(found.resume_session_id.is_none());
    }

    #[test]
    fn clear_identity_is_pty_and_old_resume_compare_and_set() {
        let r = repo();
        let id = r
            .add_with_pty_session(
                "clear-launch",
                "project",
                "/tmp/project",
                "pty-clear",
                "claude",
                "local",
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                None,
            )
            .unwrap();
        r.update_session_started(
            "clear-launch",
            "pty-clear",
            "resume-old",
            "claude",
            "local",
            None,
            None,
        )
        .unwrap();
        assert_eq!(
            r.clear_session_identity_by_pty_if_matches("pty-clear", "stale")
                .unwrap(),
            None
        );
        assert_eq!(
            r.find_by_launch_id("clear-launch")
                .unwrap()
                .unwrap()
                .resume_session_id
                .as_deref(),
            Some("resume-old")
        );
        // A new SessionStart wins the race; the delayed clear for the old id is a no-op.
        r.update_session_started(
            "clear-launch",
            "pty-clear",
            "resume-new",
            "claude",
            "local",
            None,
            None,
        )
        .unwrap();
        assert_eq!(
            r.clear_session_identity_by_pty_if_matches("pty-clear", "resume-old")
                .unwrap(),
            None
        );
        assert_eq!(
            r.find_by_launch_id("clear-launch")
                .unwrap()
                .unwrap()
                .resume_session_id
                .as_deref(),
            Some("resume-new")
        );
        assert_eq!(
            r.clear_session_identity_by_pty_if_matches("pty-clear", "resume-new")
                .unwrap(),
            Some(id)
        );
        let cleared = r.find_by_launch_id("clear-launch").unwrap().unwrap();
        assert!(cleared.resume_session_id.is_none());
    }

    #[test]
    fn clear_does_not_match_legacy_field_when_authoritative_resume_is_new() {
        let r = repo();
        r.add_with_pty_session(
            "legacy-clear",
            "project",
            "/tmp/project",
            "pty-legacy",
            "claude",
            "local",
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
        )
        .unwrap();
        r.update_session_started(
            "legacy-clear",
            "pty-legacy",
            "resume-new",
            "claude",
            "local",
            None,
            None,
        )
        .unwrap();
        let conn = r.db.connection().unwrap();
        conn.execute("UPDATE launch_history SET claude_session_id = 'resume-old' WHERE project_id = 'legacy-clear'", []).unwrap();
        drop(conn);
        assert_eq!(
            r.clear_session_identity_by_pty_if_matches("pty-legacy", "resume-old")
                .unwrap(),
            None
        );
        assert_eq!(
            r.find_by_launch_id("legacy-clear")
                .unwrap()
                .unwrap()
                .resume_session_id
                .as_deref(),
            Some("resume-new")
        );
    }

    #[test]
    fn clear_tombstone_rejects_old_issued_and_scan_replays_until_new_session_start() {
        let r = repo();
        r.add_with_pty_session(
            "tombstone-clear",
            "project",
            "/tmp/project",
            "pty-tombstone",
            "claude",
            "local",
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
        )
        .unwrap();
        r.update_session_started(
            "tombstone-clear",
            "pty-tombstone",
            "resume-old",
            "claude",
            "local",
            None,
            None,
        )
        .unwrap();
        r.clear_session_identity_by_pty_if_matches("pty-tombstone", "resume-old")
            .unwrap();
        for source in ["issued", "rollout-scan"] {
            let result = r
                .update_resume_session_with_source_by_pty("pty-tombstone", "resume-old", source)
                .unwrap();
            assert_eq!(result.unwrap().resume_session_id, "");
            assert!(r
                .find_by_launch_id("tombstone-clear")
                .unwrap()
                .unwrap()
                .resume_session_id
                .is_none());
        }
        // A valid new SessionStart removes the tombstone and installs its identity.
        r.update_session_started(
            "tombstone-clear",
            "pty-tombstone",
            "resume-new",
            "claude",
            "local",
            None,
            None,
        )
        .unwrap();
        assert_eq!(
            r.find_by_launch_id("tombstone-clear")
                .unwrap()
                .unwrap()
                .resume_session_id
                .as_deref(),
            Some("resume-new")
        );
        for source in ["issued", "rollout-scan"] {
            r.update_resume_session_with_source_by_pty("pty-tombstone", "resume-old", source)
                .unwrap();
            let current = r.find_by_launch_id("tombstone-clear").unwrap().unwrap();
            assert_eq!(current.resume_session_id.as_deref(), Some("resume-new"));
            assert_eq!(current.resume_source.as_deref(), Some("hook"));
        }
    }

    #[test]
    fn add_with_pty_session_preserves_provider_and_model_ids() {
        let r = repo();
        let launch_id = "orch-model-a";

        r.add_with_pty_session(
            launch_id,
            "my-project",
            "/tmp/my-project",
            "pty-model-a",
            "claude",
            "local",
            None,
            None,
            None,
            Some("/tmp/my-project"),
            Some("provider-a"),
            None,
            Some("claude-sonnet-4-5"),
            None,
            None,
            None,
        )
        .expect("insert");

        let found = r
            .find_by_launch_id(launch_id)
            .expect("find ok")
            .expect("row exists");

        assert_eq!(found.provider_id.as_deref(), Some("provider-a"));
        assert_eq!(found.model_id.as_deref(), Some("claude-sonnet-4-5"));
    }

    #[test]
    fn add_round_trip_preserves_provider_and_model_ids() {
        let r = repo();
        let launch_id = "launch-model-a";

        r.add(
            launch_id,
            "my-project",
            "/tmp/my-project",
            "claude",
            "local",
            None,
            None,
            None,
            Some("/tmp/my-project"),
            Some("provider-a"),
            None,
            Some("claude-sonnet-4-5"),
            None,
            None,
            None,
        )
        .expect("insert");

        let found = r
            .find_by_launch_id(launch_id)
            .expect("find ok")
            .expect("row exists");

        assert_eq!(found.provider_id.as_deref(), Some("provider-a"));
        assert_eq!(found.model_id.as_deref(), Some("claude-sonnet-4-5"));
        assert_eq!(found.provider_account_id, None);
    }

    #[test]
    fn provider_account_id_round_trips_through_add_and_add_with_pty_session() {
        let r = repo();
        r.add(
            "launch-account-a",
            "my-project",
            "/tmp/my-project",
            "claude",
            "local",
            None,
            None,
            None,
            None,
            Some("provider-a"),
            Some("work"),
            None,
            None,
            None,
            None,
        )
        .expect("insert");
        r.add_with_pty_session(
            "launch-account-b",
            "my-project",
            "/tmp/my-project",
            "pty-account-b",
            "claude",
            "local",
            None,
            None,
            None,
            None,
            Some("provider-a"),
            Some("personal"),
            None,
            None,
            None,
            None,
        )
        .expect("insert with pty");

        let account = |launch_id: &str| {
            r.find_by_launch_id(launch_id)
                .expect("find ok")
                .expect("row exists")
                .provider_account_id
        };
        assert_eq!(account("launch-account-a").as_deref(), Some("work"));
        assert_eq!(account("launch-account-b").as_deref(), Some("personal"));
        // list 走同一份列清单，也要带出来
        assert!(r
            .list(10)
            .expect("list")
            .iter()
            .any(|record| record.provider_account_id.as_deref() == Some("work")));
    }

    #[test]
    fn rows_written_before_the_account_column_load_with_a_null_account() {
        let db = Arc::new(Database::new_in_memory().expect("db"));
        db.connection()
            .expect("connection")
            .execute(
                "INSERT INTO launch_history (
                    project_id, project_name, project_path, launched_at, provider_id
                 ) VALUES ('legacy-launch', 'Legacy', '/legacy', '2026-01-01T00:00:00Z', 'provider-a')",
                [],
            )
            .expect("seed legacy row");
        let r = HistoryRepository::new(db);

        let found = r
            .find_by_launch_id("legacy-launch")
            .expect("find ok")
            .expect("row exists");
        assert_eq!(found.provider_id.as_deref(), Some("provider-a"));
        assert_eq!(found.provider_account_id, None);
    }

    #[test]
    fn bind_pty_session_records_the_resolved_account_and_keeps_the_requested_one_otherwise() {
        let r = repo();
        for launch_id in ["launch-bind-resolved", "launch-bind-unknown"] {
            r.add(
                launch_id,
                "my-project",
                "/tmp/my-project",
                "claude",
                "local",
                None,
                None,
                None,
                None,
                Some("provider-a"),
                Some("requested"),
                None,
                None,
                None,
                None,
            )
            .expect("insert");
        }

        r.bind_pty_session(
            "launch-bind-resolved",
            "pty-resolved",
            "claude",
            None,
            Some("provider-a"),
            Some("resolved"),
        )
        .expect("bind")
        .expect("matched");
        // 旧 daemon 不报实际账号：保留启动时请求的那个，而不是抹成 NULL
        r.bind_pty_session(
            "launch-bind-unknown",
            "pty-unknown",
            "claude",
            None,
            Some("provider-a"),
            None,
        )
        .expect("bind")
        .expect("matched");

        let account = |launch_id: &str| {
            r.find_by_launch_id(launch_id)
                .expect("find ok")
                .expect("row exists")
                .provider_account_id
        };
        assert_eq!(account("launch-bind-resolved").as_deref(), Some("resolved"));
        assert_eq!(account("launch-bind-unknown").as_deref(), Some("requested"));
    }

    #[test]
    fn add_with_pty_session_then_update_session_started_fills_resume_id() {
        // After hook callback arrives, update_session_started must still
        // succeed against the pre-inserted row (otherwise the cli-hook path
        // would no-op and downstream listings would miss the resume id).
        let r = repo();
        let launch_id = "orch-child-2";
        let pty_session = "pty-xyz";

        r.add_with_pty_session(
            launch_id,
            "proj",
            "/tmp/proj",
            pty_session,
            "claude",
            "local",
            None,
            None,
            None,
            None,
            None,
            None,
            None, // model_id
            None,
            None,
            None,
        )
        .expect("insert");

        let row_id = r
            .update_session_started(
                launch_id,
                pty_session,
                "resume-uuid",
                "claude",
                "local",
                None,
                None,
            )
            .expect("update ok")
            .expect("row matched");
        assert!(row_id > 0);

        let found = r
            .find_by_launch_id(launch_id)
            .expect("find ok")
            .expect("row exists");
        assert_eq!(found.pty_session_id.as_deref(), Some(pty_session));
        assert_eq!(found.resume_session_id.as_deref(), Some("resume-uuid"));
    }

    fn launch_with_resume(r: &HistoryRepository, launch_id: &str, pty: &str, source: &str) {
        r.add_with_pty_session(
            launch_id,
            "proj",
            "/tmp/proj",
            pty,
            "antigravity",
            "local",
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
        )
        .expect("insert");
        r.update_resume_session_with_source_by_pty(pty, &format!("{source}-id"), source)
            .expect("seed resume")
            .expect("row matched");
    }

    fn stored_resume(r: &HistoryRepository, launch_id: &str) -> (Option<String>, Option<String>) {
        let found = r.find_by_launch_id(launch_id).unwrap().unwrap();
        (found.resume_session_id, found.resume_source)
    }

    /// 审阅 #3：SessionStart hook（35）不能覆盖用户手动指定（40）的 resume id。
    #[test]
    fn session_started_hook_does_not_replace_a_manual_resume_id() {
        let r = repo();
        launch_with_resume(&r, "launch-manual", "pty-manual", "manual");

        r.update_session_started(
            "launch-manual",
            "pty-manual",
            "hook-id",
            "antigravity",
            "local",
            None,
            Some("/tmp/proj"),
        )
        .expect("update ok")
        .expect("row matched");

        assert_eq!(
            stored_resume(&r, "launch-manual"),
            (Some("manual-id".into()), Some("manual".into()))
        );
        // 元数据照常更新
        let found = r.find_by_launch_id("launch-manual").unwrap().unwrap();
        assert_eq!(found.launch_cwd.as_deref(), Some("/tmp/proj"));
    }

    /// 被拒时返回落库后的值（orchestrator 的 `history-updated` 广播用它）。
    #[test]
    fn rejected_session_started_reports_the_stored_identity() {
        let r = repo();
        launch_with_resume(&r, "launch-report", "pty-report", "manual");

        let stored = r
            .update_session_started_with_result(
                "launch-report",
                "pty-report",
                "hook-id",
                "antigravity",
                "local",
                None,
                None,
            )
            .unwrap()
            .unwrap();

        assert_eq!(stored.resume_session_id, "manual-id");
        assert_eq!(stored.resume_source.as_deref(), Some("manual"));

        launch_with_resume(&r, "launch-report-2", "pty-report-2", "rollout-scan");
        let stored = r
            .update_session_started_with_result(
                "launch-report-2",
                "pty-report-2",
                "hook-id",
                "codex",
                "local",
                None,
                None,
            )
            .unwrap()
            .unwrap();
        assert_eq!(stored.resume_session_id, "hook-id");
        assert_eq!(stored.resume_source.as_deref(), Some("hook"));
    }

    #[test]
    fn session_started_hook_replaces_a_backfilled_resume_id() {
        let r = repo();
        launch_with_resume(&r, "launch-backfill", "pty-backfill", "backfill");

        r.update_session_started(
            "launch-backfill",
            "pty-backfill",
            "hook-id",
            "antigravity",
            "local",
            None,
            None,
        )
        .expect("update ok")
        .expect("row matched");

        assert_eq!(
            stored_resume(&r, "launch-backfill"),
            (Some("hook-id".into()), Some("hook".into()))
        );
    }

    #[test]
    fn repeated_session_started_hook_is_idempotent() {
        let r = repo();
        launch_with_resume(&r, "launch-repeat", "pty-repeat", "rescue");
        let first = r
            .update_session_started(
                "launch-repeat",
                "pty-repeat",
                "hook-id",
                "antigravity",
                "local",
                None,
                None,
            )
            .unwrap();
        let second = r
            .update_session_started(
                "launch-repeat",
                "pty-repeat",
                "hook-id",
                "antigravity",
                "local",
                None,
                None,
            )
            .unwrap();
        assert_eq!(first, second);
        assert_eq!(
            stored_resume(&r, "launch-repeat"),
            (Some("hook-id".into()), Some("hook".into()))
        );
    }

    #[test]
    fn upsert_session_started_inserts_when_no_record_exists() {
        // GUI 经 TabBar 新建 WSL Codex 的路径：从未 INSERT 过 launch_history。
        // upsert 必须创建一条带 pty + resume 的记录，否则 reload 永远无法 codex resume。
        let r = repo();
        let launch_id = "gui-codex-1";

        let id = r
            .upsert_session_started(
                launch_id,
                "pty-gui-1",
                "019e893b-resume",
                "codex",
                "wsl",
                Some("Ubuntu"),
                Some("/mnt/i/emergency-enterprise-project"), // launch_cwd
                "/mnt/i/emergency-enterprise-project",       // project_path
                "emergency-enterprise-project",              // project_name
                None,                                        // workspace_path
            )
            .expect("upsert insert");
        assert!(id > 0);

        let found = r
            .find_by_launch_id(launch_id)
            .expect("find ok")
            .expect("row exists");
        assert_eq!(found.project_id, launch_id);
        assert_eq!(found.project_name, "emergency-enterprise-project");
        assert_eq!(found.pty_session_id.as_deref(), Some("pty-gui-1"));
        assert_eq!(found.resume_session_id.as_deref(), Some("019e893b-resume"));
        assert_eq!(found.cli_tool, "codex");
        assert_eq!(found.runtime_kind, "wsl");
    }

    #[test]
    fn upsert_session_started_updates_existing_without_duplicating() {
        // 已有记录（handleOpenTerminal / MCP 路径已 add）：upsert 走 UPDATE 分支，不新增行。
        let r = repo();
        let launch_id = "existing-1";

        r.add_with_pty_session(
            launch_id,
            "proj",
            "/tmp/proj",
            "new-pty",
            "codex",
            "wsl",
            None,
            None,
            None,
            None,
            None,
            None,
            None, // model_id
            None,
            None,
            None,
        )
        .expect("seed insert");

        let id = r
            .upsert_session_started(
                launch_id,
                "new-pty",
                "resume-xyz",
                "codex",
                "wsl",
                None,
                None,
                "/tmp/proj",
                "proj",
                None,
            )
            .expect("upsert update");
        assert!(id > 0);

        let matching: Vec<_> = r
            .list(100)
            .expect("list")
            .into_iter()
            .filter(|rec| rec.project_id == launch_id)
            .collect();
        assert_eq!(
            matching.len(),
            1,
            "upsert must not duplicate an existing record"
        );
        assert_eq!(matching[0].pty_session_id.as_deref(), Some("new-pty"));
        assert_eq!(matching[0].resume_session_id.as_deref(), Some("resume-xyz"));
    }

    #[test]
    fn update_resume_session_with_source_by_pty_round_trip() {
        // OSC 标题捕获路径：按 pty_session_id 写入 resume id + 来源，
        // 且 list/find 各查询的 mapper 必须把 resume_source 带回来。
        let r = repo();
        let launch_id = "osc-capture-1";
        let pty_session = "pty-osc-1";

        r.add_with_pty_session(
            launch_id,
            "proj",
            "/tmp/proj",
            pty_session,
            "codex",
            "local",
            None,
            None,
            None,
            None,
            None,
            None,
            None, // model_id
            None,
            None,
            None,
        )
        .expect("seed insert");

        // 无匹配 pty 时返回 None，不误写
        assert_eq!(
            r.update_resume_session_with_source_by_pty("no-such-pty", "id-x", "osc-title")
                .expect("update ok"),
            None
        );

        let selected = r
            .update_resume_session_with_source_by_pty(
                pty_session,
                "019eb252-b6bf-79f2-abfb-ff801aaaaaaa",
                "osc-title",
            )
            .expect("update ok")
            .expect("row matched");
        assert!(selected.record_id > 0);
        assert_eq!(
            selected.resume_session_id,
            "019eb252-b6bf-79f2-abfb-ff801aaaaaaa"
        );
        assert_eq!(selected.resume_source.as_deref(), Some("osc-title"));

        let found = r
            .find_by_pty_session_id(pty_session)
            .expect("find ok")
            .expect("row exists");
        assert_eq!(
            found.resume_session_id.as_deref(),
            Some("019eb252-b6bf-79f2-abfb-ff801aaaaaaa")
        );
        assert_eq!(found.resume_source.as_deref(), Some("osc-title"));

        // 标题轮换（trust 重建线程）：再次写入应覆盖为最新 id
        r.update_resume_session_with_source_by_pty(
            pty_session,
            "019eb252-ffff-79f2-abfb-ff801bbbbbbb",
            "osc-title",
        )
        .expect("update ok")
        .expect("row matched");
        let found = r
            .find_by_pty_session_id(pty_session)
            .expect("find ok")
            .expect("row exists");
        assert_eq!(
            found.resume_session_id.as_deref(),
            Some("019eb252-ffff-79f2-abfb-ff801bbbbbbb")
        );
    }

    #[test]
    fn update_resume_source_marks_existing_record() {
        let r = repo();
        let id = r
            .add_with_pty_session(
                "issued-1",
                "proj",
                "/tmp/proj",
                "pty-1",
                "claude",
                "local",
                None,
                None,
                None,
                None,
                None,
                None,
                None, // model_id
                None,
                None,
                None,
            )
            .expect("insert");

        r.update_session_id(id, "11111111-2222-3333-4444-555555555555")
            .expect("set resume id");
        r.update_resume_source(id, "issued").expect("set source");

        let found = r
            .find_by_launch_id("issued-1")
            .expect("find ok")
            .expect("row exists");
        assert_eq!(found.resume_source.as_deref(), Some("issued"));
    }

    // ---- `\\?\` UNC 污染防线（docs/35-unc-path-contamination.md）----

    /// 入库防线：`add` 写入的 launch_cwd / workspace_path 读出必须干净。
    #[cfg(windows)]
    #[test]
    fn add_strips_verbatim_prefix_from_paths() {
        let r = repo();
        r.add(
            "launch-unc-1",
            "proj",
            r"C:\proj",
            "claude",
            "local",
            None,
            Some("ws"),
            Some(r"\\?\C:\Users\me\.cc-panes-dev\workspaces\default"),
            Some(r"\\?\C:\proj"),
            None,
            None,
            None,
            None,
            None,
            None,
        )
        .expect("insert");

        let found = r
            .find_by_launch_id("launch-unc-1")
            .expect("find ok")
            .expect("row exists");
        assert_eq!(found.launch_cwd.as_deref(), Some(r"C:\proj"));
        assert_eq!(
            found.workspace_path.as_deref(),
            Some(r"C:\Users\me\.cc-panes-dev\workspaces\default")
        );
    }

    /// 根因路径：hook 上报的 UNC cwd 经 update_session_started 落库后必须干净。
    #[cfg(windows)]
    #[test]
    fn update_session_started_strips_verbatim_prefix_from_launch_cwd() {
        let r = repo();
        r.add(
            "launch-unc-2",
            "proj",
            r"C:\proj",
            "claude",
            "local",
            None,
            None,
            None,
            Some(r"C:\proj"),
            None,
            None,
            None,
            None,
            None,
            None,
        )
        .expect("insert");

        r.update_session_started(
            "launch-unc-2",
            "pty-1",
            "resume-1",
            "claude",
            "local",
            None,
            Some(r"\\?\C:\proj"),
        )
        .expect("update ok")
        .expect("row matched");

        let found = r
            .find_by_launch_id("launch-unc-2")
            .expect("find ok")
            .expect("row exists");
        assert_eq!(found.launch_cwd.as_deref(), Some(r"C:\proj"));
    }

    /// upsert 的 INSERT 分支（GUI TabBar 新建路径）同样要过防线。
    #[cfg(windows)]
    #[test]
    fn upsert_session_started_strips_verbatim_prefix_on_insert() {
        let r = repo();
        r.upsert_session_started(
            "launch-unc-3",
            "pty-2",
            "resume-2",
            "claude",
            "local",
            None,
            Some(r"\\?\C:\proj"),
            r"C:\proj",
            "proj",
            Some(r"\\?\C:\ws"),
        )
        .expect("upsert insert");

        let found = r
            .find_by_launch_id("launch-unc-3")
            .expect("find ok")
            .expect("row exists");
        assert_eq!(found.launch_cwd.as_deref(), Some(r"C:\proj"));
        assert_eq!(found.workspace_path.as_deref(), Some(r"C:\ws"));
    }

    /// 非 Windows 平台必须是 no-op：Unix 下 `\` 是合法文件名字符，不得改写。
    #[cfg(not(windows))]
    #[test]
    fn paths_are_untouched_on_unix() {
        let r = repo();
        let weird = r"/tmp/\\?\literal";
        r.add(
            "launch-unix-1",
            "proj",
            "/tmp/proj",
            "claude",
            "local",
            None,
            None,
            Some(weird),
            Some(weird),
            None,
            None,
            None,
            None,
            None,
            None,
        )
        .expect("insert");

        let found = r
            .find_by_launch_id("launch-unix-1")
            .expect("find ok")
            .expect("row exists");
        assert_eq!(found.launch_cwd.as_deref(), Some(weird));
        assert_eq!(found.workspace_path.as_deref(), Some(weird));
    }

    fn failed_launch_row(r: &HistoryRepository, launch_id: &str, pty: &str) -> i64 {
        r.add_with_pty_session(
            launch_id,
            "project",
            "/tmp/project",
            pty,
            "claude",
            "wsl",
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
        )
        .unwrap()
    }

    /// 发号事件先到、失败事件后到：记 failed + 撤回 issued id + 留墓碑。
    #[test]
    fn mark_launch_failed_revokes_already_bound_issued_id() {
        let r = repo();
        let id = failed_launch_row(&r, "fail-launch", "pty-fail");
        r.update_resume_session_with_source_by_pty("pty-fail", "issued-1", "issued")
            .unwrap();

        assert_eq!(
            r.mark_launch_failed_by_pty("pty-fail", "native-cli-missing", Some("issued-1"))
                .unwrap(),
            Some(id)
        );
        let row = r.find_by_launch_id("fail-launch").unwrap().unwrap();
        assert_eq!(row.launch_status.as_deref(), Some(LAUNCH_STATUS_FAILED));
        assert_eq!(row.failure_reason.as_deref(), Some("native-cli-missing"));
        assert!(row.resume_session_id.is_none());
        assert_eq!(
            row.resume_source.as_deref(),
            Some("clear-tombstone:issued-1")
        );
    }

    /// 失败事件先到、发号绑定后到（WSL 下 1 s 内退出，绑定窗最长 12 s）：
    /// 墓碑先写，晚到的同 id 绑定必须被拒，不能把失败启动重新标回有 id。
    #[test]
    fn mark_launch_failed_tombstone_blocks_late_issued_bind() {
        let r = repo();
        let id = failed_launch_row(&r, "fail-first", "pty-first");

        assert_eq!(
            r.mark_launch_failed_by_pty("pty-first", "native-cli-missing", Some("issued-2"))
                .unwrap(),
            Some(id)
        );
        let late = r
            .update_resume_session_with_source_by_pty("pty-first", "issued-2", "issued")
            .unwrap()
            .expect("row exists");
        assert!(
            late.resume_session_id.is_empty(),
            "late issued bind must be rejected"
        );
        let row = r.find_by_launch_id("fail-first").unwrap().unwrap();
        assert!(row.resume_session_id.is_none());
        assert_eq!(row.launch_status.as_deref(), Some(LAUNCH_STATUS_FAILED));
    }

    /// 默认发行版启动：请求不带 distro，行里 wsl_distro 为 NULL；事件带解析结果后补上，
    /// 但用户显式选过的发行版不被覆盖。
    #[test]
    fn fill_wsl_distro_only_fills_null() {
        let r = repo();
        let id = failed_launch_row(&r, "distro-launch", "pty-distro");
        assert_eq!(
            r.fill_wsl_distro_by_pty_if_null("pty-distro", "Ubuntu")
                .unwrap(),
            Some(id)
        );
        let distro_of = |launch: &str| r.find_by_launch_id(launch).unwrap().unwrap().wsl_distro;
        assert_eq!(distro_of("distro-launch").as_deref(), Some("Ubuntu"));
        r.fill_wsl_distro_by_pty_if_null("pty-distro", "Debian")
            .unwrap();
        assert_eq!(distro_of("distro-launch").as_deref(), Some("Ubuntu"));
        assert_eq!(
            r.fill_wsl_distro_by_pty_if_null("pty-none", "Ubuntu")
                .unwrap(),
            None
        );
        assert_eq!(
            r.fill_wsl_distro_by_pty_if_null("pty-distro", "  ")
                .unwrap(),
            None
        );
    }

    /// 行上已是别的（真实）id 时只记状态，不动身份；无 issued id 时也只记状态。
    #[test]
    fn mark_launch_failed_keeps_foreign_identity_and_works_without_issued_id() {
        let r = repo();
        failed_launch_row(&r, "fail-foreign", "pty-foreign");
        r.update_resume_session_with_source_by_pty("pty-foreign", "real-id", "osc-title")
            .unwrap();
        r.mark_launch_failed_by_pty("pty-foreign", "native-cli-missing", Some("issued-3"))
            .unwrap();
        let row = r.find_by_launch_id("fail-foreign").unwrap().unwrap();
        assert_eq!(row.resume_session_id.as_deref(), Some("real-id"));
        assert_eq!(row.resume_source.as_deref(), Some("osc-title"));
        assert_eq!(row.launch_status.as_deref(), Some(LAUNCH_STATUS_FAILED));

        failed_launch_row(&r, "fail-noid", "pty-noid");
        r.mark_launch_failed_by_pty("pty-noid", "native-cli-missing", None)
            .unwrap();
        let row = r.find_by_launch_id("fail-noid").unwrap().unwrap();
        assert_eq!(row.launch_status.as_deref(), Some(LAUNCH_STATUS_FAILED));
        assert!(row.resume_source.is_none());

        assert_eq!(
            r.mark_launch_failed_by_pty("pty-missing", "native-cli-missing", None)
                .unwrap(),
            None
        );
    }
}
