mod snapshot;
use crate::repository::{Database, TxOutcome};
use crate::services::{should_replace_source, should_retain_incoming};
use crate::utils::simplify_opt_path_str;
use chrono::Utc;
use rusqlite::OptionalExtension;
use rusqlite::TransactionBehavior;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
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

    /// 一批 PTY 会话的 last_prompt，一条 SQL 查完；没有的不返回。同一 PTY 有多条记录时取最近启动的。
    pub fn last_prompts_by_pty_session_ids(
        &self,
        pty_session_ids: &[String],
    ) -> Result<HashMap<String, String>, String> {
        if pty_session_ids.is_empty() {
            return Ok(HashMap::new());
        }
        let placeholders = vec!["?"; pty_session_ids.len()].join(",");
        self.db.read(|conn| {
            let query = || {
                let mut stmt = conn.prepare(&format!(
                    "SELECT pty_session_id, last_prompt
                     FROM launch_history
                     WHERE pty_session_id IN ({placeholders}) AND last_prompt IS NOT NULL
                     ORDER BY launched_at ASC"
                ))?;
                let rows = stmt
                    .query_map(rusqlite::params_from_iter(pty_session_ids), |row| {
                        Ok((row.get(0)?, row.get(1)?))
                    })?;
                rows.collect::<rusqlite::Result<HashMap<String, String>>>()
            };
            query().map_err(|e| {
                error!(table = "launch_history", err = %e, "SQL last_prompts_by_pty_session_ids failed");
                e.to_string()
            })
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
#[path = "history_repo_tests.rs"]
mod tests;
