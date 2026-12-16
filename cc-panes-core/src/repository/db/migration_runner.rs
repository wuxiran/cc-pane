//! 迁移执行：查当前版本、切分语句、逐条迁移各在一个事务里执行。

use super::migrations::{Migration, MIGRATIONS};
use super::Database;
use crate::utils::error::AppError;
use rusqlite::Connection;
use tracing::{error, info, warn};

impl Database {
    /// 执行版本化数据库迁移
    pub(super) fn run_migrations(conn: &Connection) -> Result<(), AppError> {
        Self::run_migrations_to(conn, i64::MAX)
    }

    /// 只迁到 `target`（含）为止。生产只走 [`Self::run_migrations`]；测试用它造出
    /// 「真的停在旧版本」的库（表结构就是旧的），而不是最新结构改个版本号。
    pub(super) fn run_migrations_to(conn: &Connection, target: i64) -> Result<(), AppError> {
        Self::ensure_migrations_table(conn)?;

        let current_version = Self::get_current_version(conn)?;
        let pending: Vec<&Migration> = MIGRATIONS
            .iter()
            .filter(|m| m.version > current_version && m.version <= target)
            .collect();

        if pending.is_empty() {
            info!(
                "Database schema is up to date (version {})",
                current_version
            );
            return Ok(());
        }

        info!(
            "Running {} pending migration(s) (current: v{}, target: v{})",
            pending.len(),
            current_version,
            pending.last().map(|m| m.version).unwrap_or(current_version),
        );

        for migration in pending {
            info!(
                "Applying migration v{}: {}",
                migration.version, migration.description
            );

            Self::apply_migration(conn, migration)?;

            info!("Migration v{} applied successfully", migration.version);
        }

        Ok(())
    }

    fn ensure_migrations_table(conn: &Connection) -> Result<(), AppError> {
        // 确保 schema_migrations 表存在
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS schema_migrations (
                version INTEGER PRIMARY KEY,
                description TEXT NOT NULL,
                applied_at TEXT NOT NULL DEFAULT (datetime('now'))
            );"
        )
        .map_err(|e| {
            error!(table = "schema_migrations", err = %e, "Failed to create schema_migrations table");
            AppError::from(format!("Failed to create schema_migrations table: {}", e))
        })
    }

    /// 执行一条迁移并记下版本号，全部在同一个事务里。
    fn apply_migration(conn: &Connection, migration: &Migration) -> Result<(), AppError> {
        // 每条迁移在一个事务内执行，保证原子性
        let tx = conn.unchecked_transaction()
            .map_err(|e| {
                error!(version = migration.version, err = %e, "Failed to begin transaction for migration");
                AppError::from(format!("Failed to begin transaction for migration v{}: {}", migration.version, e))
            })?;

        // 逐条执行，不用 execute_batch。
        //
        // 原实现把整条迁移丢给 execute_batch，再对 "duplicate column name" 整体容错。
        // 但 execute_batch **在第一条语句报错时就停止**，于是「首条 ALTER 撞上已存在的列」
        // 会被当成「整条迁移早已应用」而吞掉——**后面的建表/建索引一条都没跑**，
        // 版本号却照记，迁移从此永久跳过，库里静默缺表缺列。
        // v26（4 条连续 ALTER + 索引）与 v27（ALTER 在最前 + 建表 + 索引）都踩得到，
        // 实测有 dev 库因此停在 9 列的 terminal_session_provenance（应为 12 列）。
        //
        // 改成按语句粒度：某条 ALTER 因列已存在而失败，只跳过**这一条**，后续照常执行。
        for statement in split_sql_statements(migration.up_sql) {
            if let Err(e) = tx.execute_batch(&statement) {
                let err_msg = e.to_string();
                // SQLite 的 ALTER TABLE ADD COLUMN 对已存在列报 "duplicate column name"
                if err_msg.contains("duplicate column name") {
                    warn!(
                        version = migration.version,
                        statement = %statement_head(&statement),
                        "Column already exists, skipping this statement and continuing with the rest"
                    );
                    continue;
                }
                return Err(AppError::from(format!(
                    "Migration v{} failed on statement `{}`: {}",
                    migration.version,
                    statement_head(&statement),
                    e
                )));
            }
        }

        tx.execute(
            "INSERT OR REPLACE INTO schema_migrations (version, description) VALUES (?1, ?2)",
            rusqlite::params![migration.version, migration.description],
        )
        .map_err(|e| {
            error!(table = "schema_migrations", version = migration.version, err = %e, "Failed to record migration");
            AppError::from(format!(
                "Failed to record migration v{}: {}",
                migration.version, e
            ))
        })?;

        tx.commit().map_err(|e| {
            error!(version = migration.version, err = %e, "Failed to commit migration");
            AppError::from(format!(
                "Failed to commit migration v{}: {}",
                migration.version, e
            ))
        })
    }

    /// 获取当前数据库版本号（0 表示全新数据库）
    pub(super) fn get_current_version(conn: &Connection) -> Result<i64, AppError> {
        let version: i64 = conn
            .query_row(
                "SELECT COALESCE(MAX(version), 0) FROM schema_migrations",
                [],
                |row| row.get(0),
            )
            .map_err(|e| {
                error!(table = "schema_migrations", err = %e, "Failed to query schema version");
                AppError::from(format!("Failed to query schema version: {}", e))
            })?;
        Ok(version)
    }
}

/// 取语句首行做日志标识，避免把整段 DDL 灌进日志。
pub(super) fn statement_head(statement: &str) -> String {
    let head: String = statement
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("")
        .chars()
        .take(80)
        .collect();
    head
}

/// 把一批 DDL 按分号切成单条语句。
///
/// 只需处理迁移里实际出现的语法：单引号字符串（含 `''` 转义）、`--` 行注释、
/// `/* */` 块注释。迁移中没有触发器体，因此不需要处理 `BEGIN ... END` 内的分号。
pub(super) fn split_sql_statements(sql: &str) -> Vec<String> {
    let mut statements = Vec::new();
    let mut current = String::new();
    let mut chars = sql.chars().peekable();
    let mut in_string = false;

    while let Some(ch) = chars.next() {
        if in_string {
            current.push(ch);
            if ch == '\'' {
                // '' 是字符串内的转义单引号，不结束字符串
                if chars.peek() == Some(&'\'') {
                    current.push(chars.next().unwrap_or('\''));
                } else {
                    in_string = false;
                }
            }
            continue;
        }
        match ch {
            '\'' => {
                in_string = true;
                current.push(ch);
            }
            '-' if chars.peek() == Some(&'-') => {
                // 行注释：丢弃到行尾
                for next in chars.by_ref() {
                    if next == '\n' {
                        current.push('\n');
                        break;
                    }
                }
            }
            '/' if chars.peek() == Some(&'*') => {
                chars.next();
                let mut prev = '\0';
                for next in chars.by_ref() {
                    if prev == '*' && next == '/' {
                        break;
                    }
                    prev = next;
                }
            }
            ';' => {
                if !current.trim().is_empty() {
                    statements.push(current.trim().to_string());
                }
                current.clear();
            }
            _ => current.push(ch),
        }
    }
    if !current.trim().is_empty() {
        statements.push(current.trim().to_string());
    }
    statements
}
