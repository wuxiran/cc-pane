use crate::models::Project;
use crate::repository::Database;
use crate::utils::{project_identity_key, repair_persisted_project_path};
use rusqlite::params;
use rusqlite::TransactionBehavior;
use std::collections::HashMap;
use std::sync::Arc;
use tracing::error;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct ProjectIdentityMigrationReport {
    pub projects_updated: usize,
    pub duplicates_removed: usize,
}

struct ProjectIdentityWinner {
    id: String,
    original_path: String,
    persisted_path: String,
    original_alias: Option<String>,
    merged_alias: Option<String>,
}

/// 项目数据访问层 - 纯 CRUD 操作，不含业务逻辑
pub struct ProjectRepository {
    db: Arc<Database>,
}

impl ProjectRepository {
    pub fn new(db: Arc<Database>) -> Self {
        Self { db }
    }

    /// Deduplicate legacy SQLite registrations and repair unusable cross-host paths in one
    /// transaction. The identity key is never used as the persisted launch path.
    ///
    /// The earliest `(created_at, rowid)` record wins. A later non-empty alias only fills an
    /// empty winner alias; conflicting non-empty values keep the earliest registration.
    pub fn migrate_project_identities(&self) -> Result<ProjectIdentityMigrationReport, String> {
        self.db.write_tx(TransactionBehavior::Deferred, |tx| {
            let mut stmt = tx
                .prepare(
                    "SELECT id, path, alias
                       FROM projects
                   ORDER BY created_at ASC, rowid ASC",
                )
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map([], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, Option<String>>(2)?,
                    ))
                })
                .map_err(|e| e.to_string())?;

            let mut winners = Vec::<ProjectIdentityWinner>::new();
            let mut winner_by_identity = HashMap::<String, usize>::new();
            let mut duplicate_ids = Vec::<String>::new();
            for row in rows {
                let (id, path, alias) = row.map_err(|e| e.to_string())?;
                let identity = project_identity_key(&path);
                if let Some(index) = winner_by_identity.get(&identity).copied() {
                    let winner = &mut winners[index];
                    fill_non_empty(&mut winner.merged_alias, alias);
                    duplicate_ids.push(id);
                    continue;
                }

                winner_by_identity.insert(identity, winners.len());
                winners.push(ProjectIdentityWinner {
                    id,
                    persisted_path: repair_persisted_project_path(&path),
                    original_path: path,
                    original_alias: alias.clone(),
                    merged_alias: alias,
                });
            }
            drop(stmt);

            for id in &duplicate_ids {
                tx.execute("DELETE FROM projects WHERE id = ?1", params![id])
                    .map_err(|e| e.to_string())?;
            }

            let mut projects_updated = 0;
            for winner in &winners {
                if winner.original_path == winner.persisted_path
                    && winner.original_alias == winner.merged_alias
                {
                    continue;
                }
                tx.execute(
                    "UPDATE projects SET path = ?1, alias = ?2 WHERE id = ?3",
                    params![winner.persisted_path, winner.merged_alias, winner.id],
                )
                .map_err(|e| e.to_string())?;
                projects_updated += 1;
            }

            Ok(ProjectIdentityMigrationReport {
                projects_updated,
                duplicates_removed: duplicate_ids.len(),
            })
        })
    }

    /// 获取所有项目列表
    pub fn list(&self) -> Result<Vec<Project>, String> {
        self.db.read(|conn| {
            let mut stmt = conn
                .prepare(
                    "SELECT id, name, path, created_at, alias FROM projects ORDER BY created_at DESC",
                )
                .map_err(|e| {
                    error!(table = "projects", err = %e, "SQL prepare failed");
                    e.to_string()
                })?;

            let projects = stmt
                .query_map([], |row| {
                    Ok(Project {
                        id: row.get(0)?,
                        name: row.get(1)?,
                        path: row.get(2)?,
                        created_at: row.get(3)?,
                        alias: row.get(4)?,
                    })
                })
                .map_err(|e| {
                    error!(table = "projects", err = %e, "SQL query_map failed");
                    e.to_string()
                })?
                .filter_map(|r| r.ok())
                .collect();

            Ok(projects)
        })
    }

    /// 根据 ID 获取单个项目
    pub fn get(&self, id: &str) -> Result<Option<Project>, String> {
        self.db.read(|conn| {
            let result = conn.query_row(
                "SELECT id, name, path, created_at, alias FROM projects WHERE id = ?1",
                params![id],
                |row| {
                    Ok(Project {
                        id: row.get(0)?,
                        name: row.get(1)?,
                        path: row.get(2)?,
                        created_at: row.get(3)?,
                        alias: row.get(4)?,
                    })
                },
            );

            match result {
                Ok(project) => Ok(Some(project)),
                Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
                Err(e) => {
                    error!(table = "projects", err = %e, "SQL query failed");
                    Err(e.to_string())
                }
            }
        })
    }

    /// 插入新项目
    pub fn insert(&self, project: &Project) -> Result<(), String> {
        self.db.write(|conn| {
            conn.execute(
                "INSERT INTO projects (id, name, path, created_at) VALUES (?1, ?2, ?3, ?4)",
                params![project.id, project.name, project.path, project.created_at],
            )
            .map_err(|e| {
                if e.to_string().contains("UNIQUE") {
                    error!(table = "projects", path = %project.path, "Insert failed: project already exists");
                    "Project already exists".to_string()
                } else {
                    error!(table = "projects", err = %e, "SQL insert failed");
                    e.to_string()
                }
            })?;

            Ok(())
        })
    }

    /// 删除项目
    pub fn delete(&self, id: &str) -> Result<bool, String> {
        self.db.write(|conn| {
            let affected = conn
                .execute("DELETE FROM projects WHERE id = ?1", params![id])
                .map_err(|e| {
                    error!(table = "projects", id = %id, err = %e, "SQL delete failed");
                    e.to_string()
                })?;

            Ok(affected > 0)
        })
    }

    /// 更新项目名称
    pub fn update_name(&self, id: &str, name: &str) -> Result<bool, String> {
        self.db.write(|conn| {
            let affected = conn
                .execute(
                    "UPDATE projects SET name = ?1 WHERE id = ?2",
                    params![name, id],
                )
                .map_err(|e| {
                    error!(table = "projects", id = %id, err = %e, "SQL update_name failed");
                    e.to_string()
                })?;

            Ok(affected > 0)
        })
    }

    /// 检查路径是否已存在
    pub fn exists_by_path(&self, path: &str) -> Result<bool, String> {
        self.db.read(|conn| {
            let count: i32 = conn
                .query_row(
                    "SELECT COUNT(*) FROM projects WHERE path = ?1",
                    params![path],
                    |row| row.get(0),
                )
                .map_err(|e| {
                    error!(table = "projects", err = %e, "SQL exists_by_path query failed");
                    e.to_string()
                })?;

            Ok(count > 0)
        })
    }

    /// Check project identity across local Windows, `/mnt`, and WSL UNC representations.
    pub fn exists_by_identity(&self, path: &str) -> Result<bool, String> {
        let identity = project_identity_key(path);
        self.db.read(|conn| {
            let mut stmt = conn.prepare("SELECT path FROM projects").map_err(|e| {
                error!(table = "projects", err = %e, "SQL exists_by_identity prepare failed");
                e.to_string()
            })?;
            let mut rows = stmt.query([]).map_err(|e| e.to_string())?;
            while let Some(row) = rows.next().map_err(|e| e.to_string())? {
                let registered: String = row.get(0).map_err(|e| e.to_string())?;
                if project_identity_key(&registered) == identity {
                    return Ok(true);
                }
            }
            Ok(false)
        })
    }

    /// 更新项目别名
    pub fn update_alias(&self, id: &str, alias: Option<&str>) -> Result<bool, String> {
        self.db.write(|conn| {
            let affected = conn
                .execute(
                    "UPDATE projects SET alias = ?1 WHERE id = ?2",
                    params![alias, id],
                )
                .map_err(|e| {
                    error!(table = "projects", id = %id, err = %e, "SQL update_alias failed");
                    e.to_string()
                })?;

            Ok(affected > 0)
        })
    }
}

fn fill_non_empty(target: &mut Option<String>, candidate: Option<String>) {
    let target_has_value = target
        .as_deref()
        .is_some_and(|value| !value.trim().is_empty());
    let candidate_has_value = candidate
        .as_deref()
        .is_some_and(|value| !value.trim().is_empty());
    if !target_has_value && candidate_has_value {
        *target = candidate;
    }
}

#[cfg(test)]
#[path = "project_repo_tests.rs"]
mod tests;
