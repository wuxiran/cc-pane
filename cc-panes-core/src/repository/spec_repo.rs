use crate::models::spec::{SpecEntry, SpecStatus};
use crate::repository::{Database, DbWrite, TxOutcome};
use crate::utils::error::AppError;
use rusqlite::TransactionBehavior;
use std::sync::Arc;

pub struct SpecRepository {
    db: Arc<Database>,
}

impl SpecRepository {
    pub fn new(db: Arc<Database>) -> Self {
        Self { db }
    }

    /// 插入 Spec 记录
    pub fn insert(&self, entry: &SpecEntry) -> Result<(), String> {
        self.db.write(|conn| {
            conn.execute(
                "INSERT INTO specs (id, project_path, title, file_name, status, todo_id, created_at, updated_at, archived_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                rusqlite::params![
                    entry.id,
                    entry.project_path,
                    entry.title,
                    entry.file_name,
                    entry.status.as_str(),
                    entry.todo_id,
                    entry.created_at,
                    entry.updated_at,
                    entry.archived_at,
                ],
            )
            .map_err(|e| format!("Failed to insert spec: {}", e))?;
            Ok(())
        })
    }

    /// 根据 ID 获取 Spec
    pub fn get(&self, id: &str) -> Result<Option<SpecEntry>, String> {
        self.db.read(|conn| {
            let mut stmt = conn
                .prepare(
                    "SELECT id, project_path, title, file_name, status, todo_id, created_at, updated_at, archived_at
                     FROM specs WHERE id = ?1",
                )
                .map_err(|e| format!("Failed to prepare spec query: {}", e))?;

            let result = stmt
                .query_row(rusqlite::params![id], |row| Ok(Self::row_to_entry(row)))
                .optional()
                .map_err(|e| format!("Failed to query spec: {}", e))?;

            match result {
                Some(entry) => Ok(Some(entry)),
                None => Ok(None),
            }
        })
    }

    /// 按项目路径列出 Spec（可选按状态筛选）
    pub fn list_by_project(
        &self,
        project_path: &str,
        status: Option<&SpecStatus>,
    ) -> Result<Vec<SpecEntry>, String> {
        self.db.read(|conn| {

            let (sql, params): (String, Vec<Box<dyn rusqlite::types::ToSql>>) = match status {
                Some(s) => (
                    "SELECT id, project_path, title, file_name, status, todo_id, created_at, updated_at, archived_at
                     FROM specs WHERE project_path = ?1 AND status = ?2 ORDER BY created_at DESC"
                        .to_string(),
                    vec![
                        Box::new(project_path.to_string()),
                        Box::new(s.as_str().to_string()),
                    ],
                ),
                None => (
                    "SELECT id, project_path, title, file_name, status, todo_id, created_at, updated_at, archived_at
                     FROM specs WHERE project_path = ?1 ORDER BY created_at DESC"
                        .to_string(),
                    vec![Box::new(project_path.to_string())],
                ),
            };

            let mut stmt = conn
                .prepare(&sql)
                .map_err(|e| format!("Failed to prepare list specs: {}", e))?;

            let params_ref: Vec<&dyn rusqlite::types::ToSql> =
                params.iter().map(|p| p.as_ref()).collect();

            let entries = stmt
                .query_map(params_ref.as_slice(), |row| Ok(Self::row_to_entry(row)))
                .map_err(|e| format!("Failed to query specs: {}", e))?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| format!("Failed to collect specs: {}", e))?;

            Ok(entries)
        })
    }

    /// 更新 Spec 元数据
    pub fn update(
        &self,
        id: &str,
        title: Option<&str>,
        file_name: Option<&str>,
        status: Option<&SpecStatus>,
        todo_id: Option<&str>,
        archived_at: Option<&str>,
    ) -> Result<bool, String> {
        self.db
            .write(|conn| Self::update_on(conn, id, title, file_name, status, todo_id, archived_at))
    }

    /// 在一个事务里更新元数据（字段同 [`Self::update`]），`before_commit` 成功之后才提交
    /// （「先改库、事务内做外部效果、再提交」）。事务从 `UPDATE` 起就持有写锁，同一个库上的
    /// [`Self::touch_then`]（spec 保存）因此和它串行：进程内靠连接互斥，跨进程靠 SQLite 写锁。
    ///
    /// - 行不存在：返回 `Ok(false)`，不调用 `before_commit`；
    /// - `UPDATE` 失败：返回 `Err`，不调用 `before_commit`；
    /// - `before_commit` 失败：回滚，原样返回它的错误；
    /// - `COMMIT` 失败：返回 `Err`，`before_commit` 的外部效果要由调用方撤销。
    #[allow(clippy::too_many_arguments)]
    pub fn update_then(
        &self,
        id: &str,
        title: Option<&str>,
        file_name: Option<&str>,
        status: Option<&SpecStatus>,
        archived_at: Option<&str>,
        before_commit: impl FnOnce() -> Result<(), String>,
    ) -> Result<bool, String> {
        // `before_commit` 动文件（rename 进 / 出 `archived/`）：同 `touch_then`，follower 上不允许。
        self.refuse_side_effect_on_follower("update_then")?;
        self.db
            .write_tx_outcome(TransactionBehavior::Deferred, |tx| {
                // 行不存在：与原来一样回滚（原来提前返回、事务随 drop 回滚）。
                if !Self::update_on(tx, id, title, file_name, status, None, archived_at)? {
                    return Ok(TxOutcome::Rollback(false));
                }
                before_commit()?;
                Ok(TxOutcome::Commit(true))
            })
    }

    #[allow(clippy::too_many_arguments)]
    fn update_on(
        conn: &DbWrite<'_>,
        id: &str,
        title: Option<&str>,
        file_name: Option<&str>,
        status: Option<&SpecStatus>,
        todo_id: Option<&str>,
        archived_at: Option<&str>,
    ) -> Result<bool, String> {
        let mut sets = vec![];
        let mut params: Vec<Box<dyn rusqlite::types::ToSql>> = vec![];

        if let Some(t) = title {
            sets.push(format!("title = ?{}", params.len() + 1));
            params.push(Box::new(t.to_string()));
        }
        if let Some(f) = file_name {
            sets.push(format!("file_name = ?{}", params.len() + 1));
            params.push(Box::new(f.to_string()));
        }
        if let Some(s) = status {
            sets.push(format!("status = ?{}", params.len() + 1));
            params.push(Box::new(s.as_str().to_string()));
        }
        if let Some(tid) = todo_id {
            sets.push(format!("todo_id = ?{}", params.len() + 1));
            params.push(Box::new(tid.to_string()));
        }
        if let Some(at) = archived_at {
            sets.push(format!("archived_at = ?{}", params.len() + 1));
            params.push(Box::new(at.to_string()));
        }

        // 总是更新 updated_at
        sets.push(format!("updated_at = ?{}", params.len() + 1));
        params.push(Box::new(chrono::Utc::now().to_rfc3339()));

        // WHERE id = ?
        params.push(Box::new(id.to_string()));
        let sql = format!(
            "UPDATE specs SET {} WHERE id = ?{}",
            sets.join(", "),
            params.len()
        );

        let rows = conn
            .execute(
                &sql,
                params
                    .iter()
                    .map(|p| p.as_ref())
                    .collect::<Vec<_>>()
                    .as_slice(),
            )
            .map_err(|e| format!("Failed to update spec: {}", e))?;
        Ok(rows > 0)
    }

    /// 在一个事务里刷新 `updated_at`，`before_commit` 成功之后才提交
    /// （「先写文件、再提交元数据」）。`before_commit` 拿到的是事务里读出的这一行，
    /// 文件位置（`status`、`file_name`）和这次提交的是同一份数据。
    ///
    /// - 行不存在：返回 `Ok(false)`，不调用 `before_commit`；
    /// - `UPDATE` 失败（库只读、锁超时……）：返回 `Err`，不调用 `before_commit`；
    /// - `before_commit` 失败：回滚，原样返回它的错误；
    /// - `COMMIT` 失败：返回 `Err`。此时 `before_commit` 的外部效果（文件已替换）已经发生，
    ///   回滚不了——调用方要接受「文件是新的、`updated_at` 没前进」这个窗口。
    pub fn touch_then(
        &self,
        id: &str,
        before_commit: impl FnOnce(&SpecEntry) -> Result<(), String>,
    ) -> Result<bool, String> {
        // `before_commit` 写文件：follower 的写事务里不允许非 DB 副作用（docs/123 S2 记录），
        // 回滚不了。daemon 上的 spec 保存要先改成「先 DB 后文件」，留给 S8b-2。
        self.refuse_side_effect_on_follower("touch_then")?;
        self.db.write_tx_outcome(TransactionBehavior::Deferred, |tx| {
            let rows = tx
                .execute(
                    "UPDATE specs SET updated_at = ?1 WHERE id = ?2",
                    rusqlite::params![chrono::Utc::now().to_rfc3339(), id],
                )
                .map_err(|e| format!("Failed to update spec metadata: {}", e))?;
            if rows == 0 {
                return Ok(TxOutcome::Rollback(false));
            }
            let entry = tx
                .query_row(
                    "SELECT id, project_path, title, file_name, status, todo_id, created_at, updated_at, archived_at
                     FROM specs WHERE id = ?1",
                    rusqlite::params![id],
                    |row| Ok(Self::row_to_entry(row)),
                )
                .map_err(|e| format!("Failed to read spec metadata: {}", e))?;
            before_commit(&entry)?;
            Ok(TxOutcome::Commit(true))
        })
    }

    /// 取消项目中所有 active spec（用于激活新 spec 前）
    pub fn deactivate_all(&self, project_path: &str) -> Result<(), String> {
        self.db.write(|conn| {
            conn.execute(
                "UPDATE specs SET status = 'draft', updated_at = ?1 WHERE project_path = ?2 AND status = 'active'",
                rusqlite::params![chrono::Utc::now().to_rfc3339(), project_path],
            )
            .map_err(|e| format!("Failed to deactivate specs: {}", e))?;
            Ok(())
        })
    }

    /// 获取项目的 active spec
    pub fn get_active(&self, project_path: &str) -> Result<Option<SpecEntry>, String> {
        self.db.read(|conn| {
            let mut stmt = conn
                .prepare(
                    "SELECT id, project_path, title, file_name, status, todo_id, created_at, updated_at, archived_at
                     FROM specs WHERE project_path = ?1 AND status = 'active' LIMIT 1",
                )
                .map_err(|e| format!("Failed to prepare active spec query: {}", e))?;

            let result = stmt
                .query_row(rusqlite::params![project_path], |row| {
                    Ok(Self::row_to_entry(row))
                })
                .optional()
                .map_err(|e| format!("Failed to query active spec: {}", e))?;

            match result {
                Some(entry) => Ok(Some(entry)),
                None => Ok(None),
            }
        })
    }

    /// 删除 Spec 记录
    pub fn delete(&self, id: &str) -> Result<bool, String> {
        self.db.write(|conn| {
            let rows = conn
                .execute("DELETE FROM specs WHERE id = ?1", rusqlite::params![id])
                .map_err(|e| format!("Failed to delete spec: {}", e))?;
            Ok(rows > 0)
        })
    }

    /// 在一个事务里删除 Spec 记录和它关联的 Todo（含子任务），返回删掉的那一行。
    /// 关联的 `todo_id` 在事务里读，和删除的是同一份数据。行不存在时返回 `Ok(None)`、什么都不删。
    /// 任何一步失败都回滚：记录和 Todo 一起留着。
    pub fn delete_with_todo(&self, id: &str) -> Result<Option<SpecEntry>, String> {
        self.db.write_tx_outcome(TransactionBehavior::Deferred, |tx| {
        let entry = tx
            .query_row(
                "SELECT id, project_path, title, file_name, status, todo_id, created_at, updated_at, archived_at
                 FROM specs WHERE id = ?1",
                rusqlite::params![id],
                |row| Ok(Self::row_to_entry(row)),
            )
            .optional()
            .map_err(|e| format!("Failed to query spec: {}", e))?;
        let Some(entry) = entry else {
            return Ok(TxOutcome::Rollback(None));
        };
        if let Some(todo_id) = entry.todo_id.as_deref() {
            crate::repository::TodoRepository::delete_on(tx, todo_id)
                .map_err(|e| format!("Failed to delete spec todo: {}", e))?;
        }
        tx.execute("DELETE FROM specs WHERE id = ?1", rusqlite::params![id])
            .map_err(|e| format!("Failed to delete spec: {}", e))?;
        Ok(TxOutcome::Commit(Some(entry)))
        })
    }

    /// 事务里回调做文件副作用的方法（`touch_then`、`update_then`）在 follower 上一律拒绝：
    /// follower 的写事务里不允许非 DB 副作用（docs/123 S2 记录、§8.4a）。
    fn refuse_side_effect_on_follower(&self, method: &str) -> Result<(), String> {
        if !self.db.is_follower() {
            return Ok(());
        }
        Err(AppError::coded(
            "DB_FOLLOWER_SIDE_EFFECT_IN_TX",
            format!(
                "{method} runs a file operation inside the transaction; not allowed on a follower"
            ),
        )
        .to_string())
    }

    /// 行映射
    fn row_to_entry(row: &rusqlite::Row) -> SpecEntry {
        let status_str: String = row.get(4).unwrap_or_default();
        SpecEntry {
            id: row.get(0).unwrap_or_default(),
            project_path: row.get(1).unwrap_or_default(),
            title: row.get(2).unwrap_or_default(),
            file_name: row.get(3).unwrap_or_default(),
            status: status_str.parse().unwrap_or(SpecStatus::Draft),
            todo_id: row.get(5).unwrap_or(None),
            created_at: row.get(6).unwrap_or_default(),
            updated_at: row.get(7).unwrap_or_default(),
            archived_at: row.get(8).unwrap_or(None),
        }
    }
}

use rusqlite::OptionalExtension;

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> SpecRepository {
        let db = Arc::new(Database::new_in_memory().expect("创建内存数据库失败"));
        SpecRepository::new(db)
    }

    #[test]
    fn test_insert_and_get() {
        let repo = setup();
        let entry = SpecEntry {
            id: "spec-1".to_string(),
            project_path: "/path/to/project".to_string(),
            title: "Add dark mode".to_string(),
            file_name: "add-dark-mode.spec.md".to_string(),
            status: SpecStatus::Draft,
            todo_id: None,
            created_at: "2026-03-15T00:00:00Z".to_string(),
            updated_at: "2026-03-15T00:00:00Z".to_string(),
            archived_at: None,
        };
        repo.insert(&entry).unwrap();

        let result = repo.get("spec-1").unwrap();
        assert!(result.is_some());
        let got = result.unwrap();
        assert_eq!(got.title, "Add dark mode");
        assert_eq!(got.status, SpecStatus::Draft);
    }

    #[test]
    fn test_list_by_project() {
        let repo = setup();
        for i in 0..3 {
            repo.insert(&SpecEntry {
                id: format!("spec-{}", i),
                project_path: "/project".to_string(),
                title: format!("Spec {}", i),
                file_name: format!("spec-{}.spec.md", i),
                status: if i == 0 {
                    SpecStatus::Active
                } else {
                    SpecStatus::Draft
                },
                todo_id: None,
                created_at: "2026-03-15T00:00:00Z".to_string(),
                updated_at: "2026-03-15T00:00:00Z".to_string(),
                archived_at: None,
            })
            .unwrap();
        }

        let all = repo.list_by_project("/project", None).unwrap();
        assert_eq!(all.len(), 3);

        let drafts = repo
            .list_by_project("/project", Some(&SpecStatus::Draft))
            .unwrap();
        assert_eq!(drafts.len(), 2);
    }

    #[test]
    fn test_update() {
        let repo = setup();
        repo.insert(&SpecEntry {
            id: "spec-u".to_string(),
            project_path: "/project".to_string(),
            title: "Old title".to_string(),
            file_name: "old.spec.md".to_string(),
            status: SpecStatus::Draft,
            todo_id: None,
            created_at: "2026-03-15T00:00:00Z".to_string(),
            updated_at: "2026-03-15T00:00:00Z".to_string(),
            archived_at: None,
        })
        .unwrap();

        let updated = repo
            .update(
                "spec-u",
                Some("New title"),
                None,
                Some(&SpecStatus::Active),
                None,
                None,
            )
            .unwrap();
        assert!(updated);

        let got = repo.get("spec-u").unwrap().unwrap();
        assert_eq!(got.title, "New title");
        assert_eq!(got.status, SpecStatus::Active);
    }

    #[test]
    fn test_deactivate_all() {
        let repo = setup();
        repo.insert(&SpecEntry {
            id: "spec-a".to_string(),
            project_path: "/project".to_string(),
            title: "Active spec".to_string(),
            file_name: "active.spec.md".to_string(),
            status: SpecStatus::Active,
            todo_id: None,
            created_at: "2026-03-15T00:00:00Z".to_string(),
            updated_at: "2026-03-15T00:00:00Z".to_string(),
            archived_at: None,
        })
        .unwrap();

        repo.deactivate_all("/project").unwrap();
        let got = repo.get("spec-a").unwrap().unwrap();
        assert_eq!(got.status, SpecStatus::Draft);
    }

    #[test]
    fn test_get_active() {
        let repo = setup();
        repo.insert(&SpecEntry {
            id: "spec-active".to_string(),
            project_path: "/project".to_string(),
            title: "Active".to_string(),
            file_name: "active.spec.md".to_string(),
            status: SpecStatus::Active,
            todo_id: None,
            created_at: "2026-03-15T00:00:00Z".to_string(),
            updated_at: "2026-03-15T00:00:00Z".to_string(),
            archived_at: None,
        })
        .unwrap();

        let active = repo.get_active("/project").unwrap();
        assert!(active.is_some());
        assert_eq!(active.unwrap().id, "spec-active");

        let none = repo.get_active("/other").unwrap();
        assert!(none.is_none());
    }

    #[test]
    fn test_delete() {
        let repo = setup();
        repo.insert(&SpecEntry {
            id: "spec-d".to_string(),
            project_path: "/project".to_string(),
            title: "To delete".to_string(),
            file_name: "del.spec.md".to_string(),
            status: SpecStatus::Draft,
            todo_id: None,
            created_at: "2026-03-15T00:00:00Z".to_string(),
            updated_at: "2026-03-15T00:00:00Z".to_string(),
            archived_at: None,
        })
        .unwrap();

        assert!(repo.delete("spec-d").unwrap());
        assert!(repo.get("spec-d").unwrap().is_none());
    }

    fn insert_draft(repo: &SpecRepository, id: &str) {
        repo.insert(&SpecEntry {
            id: id.to_string(),
            project_path: "/project".to_string(),
            title: "T".to_string(),
            file_name: format!("{id}.spec.md"),
            status: SpecStatus::Draft,
            todo_id: None,
            created_at: "2026-03-15T00:00:00Z".to_string(),
            updated_at: "2026-03-15T00:00:00Z".to_string(),
            archived_at: None,
        })
        .unwrap();
    }

    #[test]
    fn touch_then_reports_a_missing_row_without_running_the_hook() {
        let repo = setup();
        let mut ran = false;
        let touched = repo
            .touch_then("missing", |_| {
                ran = true;
                Ok(())
            })
            .unwrap();
        assert!(!touched);
        assert!(!ran);
    }

    #[test]
    fn touch_then_commits_only_after_the_hook_succeeds() {
        let repo = setup();
        insert_draft(&repo, "spec-t");
        let error = repo
            .touch_then("spec-t", |_| Err("disk full".to_string()))
            .unwrap_err();
        assert_eq!(error, "disk full");
        assert_eq!(
            repo.get("spec-t").unwrap().unwrap().updated_at,
            "2026-03-15T00:00:00Z",
            "hook failure rolls the metadata back"
        );

        let mut seen = None;
        assert!(repo
            .touch_then("spec-t", |entry| {
                seen = Some(entry.file_name.clone());
                Ok(())
            })
            .unwrap());
        assert_eq!(seen.as_deref(), Some("spec-t.spec.md"));
        assert_ne!(
            repo.get("spec-t").unwrap().unwrap().updated_at,
            "2026-03-15T00:00:00Z"
        );
    }
}
