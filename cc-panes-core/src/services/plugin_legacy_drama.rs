//! 短剧制作台改成官方插件（drama-studio）时的数据交接。
//!
//! 内置版把数据存在 `drama_projects / drama_episodes / drama_shots` 三张表（db.rs 迁移 38）。
//! 插件只能读自己的 `plugin-data/drama-studio/`，所以启动时把这三张表原样导成
//! `legacy-import.json`（`{ projects, episodes, shots }`，每行带全部列），插件首次运行时导入。
//!
//! 只用原始 SQL、按列名泛化读取，不依赖 drama 的 service / model —— 那些代码删掉后这里照样能跑。
//! 幂等：文件已存在就不再导；表不存在或全空就什么都不写；永远不删表。

use crate::utils::{AppError, AppResult};
use rusqlite::types::ValueRef;
use rusqlite::Connection;
use serde_json::{Map, Value};
use std::fs;
use std::path::{Path, PathBuf};
use tracing::info;

/// 接手数据的插件 id。
pub const DRAMA_PLUGIN_ID: &str = "drama-studio";
/// 导出文件名（`host.data.get("legacy-import")` 能直接读到）。
pub const LEGACY_IMPORT_FILE: &str = "legacy-import.json";

const TABLES: [(&str, &str); 3] = [
    ("projects", "drama_projects"),
    ("episodes", "drama_episodes"),
    ("shots", "drama_shots"),
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LegacyDramaExport {
    /// 已写出文件；各表行数。
    Exported {
        path: PathBuf,
        projects: usize,
        episodes: usize,
        shots: usize,
    },
    /// 之前导过（文件已存在）。
    AlreadyExported,
    /// 没有表或表都是空的。
    NothingToExport,
}

fn table_exists(conn: &Connection, table: &str) -> AppResult<bool> {
    let count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
            [table],
            |row| row.get(0),
        )
        .map_err(|e| AppError::from(e.to_string()))?;
    Ok(count > 0)
}

fn json_of(value: ValueRef<'_>) -> Value {
    match value {
        ValueRef::Null => Value::Null,
        ValueRef::Integer(n) => Value::from(n),
        ValueRef::Real(f) => serde_json::Number::from_f64(f)
            .map(Value::Number)
            .unwrap_or(Value::Null),
        ValueRef::Text(bytes) => Value::String(String::from_utf8_lossy(bytes).into_owned()),
        // 这几张表没有 BLOB 列；万一有，按十六进制文本保留，不丢数据
        ValueRef::Blob(bytes) => Value::String(bytes.iter().map(|b| format!("{b:02x}")).collect()),
    }
}

/// 整张表按行导出，每行是 `{ 列名: 值 }`。按 rowid 排序，结果稳定。
fn dump_table(conn: &Connection, table: &str) -> AppResult<Vec<Value>> {
    if !table_exists(conn, table)? {
        return Ok(Vec::new());
    }
    // 表名来自上面的常量，不是外部输入
    let mut stmt = conn
        .prepare(&format!("SELECT * FROM {table} ORDER BY rowid"))
        .map_err(|e| AppError::from(e.to_string()))?;
    let columns: Vec<String> = stmt.column_names().iter().map(|c| c.to_string()).collect();
    let rows = stmt
        .query_map([], |row| {
            let mut object = Map::new();
            for (index, column) in columns.iter().enumerate() {
                object.insert(column.clone(), json_of(row.get_ref(index)?));
            }
            Ok(Value::Object(object))
        })
        .map_err(|e| AppError::from(e.to_string()))?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|e| AppError::from(e.to_string()))
}

/// 把旧短剧表导到 `<plugin_data_root>/drama-studio/legacy-import.json`（见模块说明）。
pub fn export_legacy_drama(
    conn: &Connection,
    plugin_data_root: &Path,
) -> AppResult<LegacyDramaExport> {
    let dir = plugin_data_root.join(DRAMA_PLUGIN_ID);
    let path = dir.join(LEGACY_IMPORT_FILE);
    if path.exists() {
        return Ok(LegacyDramaExport::AlreadyExported);
    }
    let mut payload = Map::new();
    let mut counts = [0usize; 3];
    for (index, (key, table)) in TABLES.iter().enumerate() {
        let rows = dump_table(conn, table)?;
        counts[index] = rows.len();
        payload.insert((*key).to_string(), Value::Array(rows));
    }
    if counts.iter().all(|n| *n == 0) {
        return Ok(LegacyDramaExport::NothingToExport);
    }
    payload.insert(
        "exportedAt".to_string(),
        Value::String(chrono::Utc::now().to_rfc3339()),
    );
    payload.insert("source".to_string(), Value::String("cc-panes-db".into()));
    let bytes = serde_json::to_vec_pretty(&Value::Object(payload))
        .map_err(|e| AppError::from(e.to_string()))?;
    fs::create_dir_all(&dir)?;
    let tmp = dir.join(format!(".{LEGACY_IMPORT_FILE}.tmp"));
    fs::write(&tmp, bytes)?;
    fs::rename(&tmp, &path)?;
    info!(
        path = %path.display(),
        projects = counts[0],
        episodes = counts[1],
        shots = counts[2],
        "plugin: exported legacy drama tables for the drama-studio plugin"
    );
    Ok(LegacyDramaExport::Exported {
        path,
        projects: counts[0],
        episodes: counts[1],
        shots: counts[2],
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn schema(conn: &Connection) {
        conn.execute_batch(
            "CREATE TABLE drama_projects (id TEXT PRIMARY KEY, workspace_id TEXT NOT NULL, title TEXT NOT NULL,
                description TEXT NOT NULL DEFAULT '', created_at TEXT NOT NULL, updated_at TEXT NOT NULL);
             CREATE TABLE drama_episodes (id TEXT PRIMARY KEY, drama_id TEXT NOT NULL, ordinal INTEGER NOT NULL DEFAULT 0,
                title TEXT NOT NULL, screenplay TEXT NOT NULL DEFAULT '', created_at TEXT NOT NULL, updated_at TEXT NOT NULL);
             CREATE TABLE drama_shots (id TEXT PRIMARY KEY, episode_id TEXT NOT NULL, ordinal INTEGER NOT NULL DEFAULT 0,
                title TEXT NOT NULL DEFAULT '', dialogue TEXT NOT NULL DEFAULT '', prompt TEXT NOT NULL DEFAULT '',
                image_node_id TEXT, image_run_id TEXT, video_node_id TEXT, video_run_id TEXT,
                created_at TEXT NOT NULL, updated_at TEXT NOT NULL);",
        )
        .unwrap();
    }

    #[test]
    fn exports_all_rows_once_and_keeps_tables() {
        let tmp = TempDir::new().unwrap();
        let conn = Connection::open_in_memory().unwrap();
        schema(&conn);
        assert_eq!(
            export_legacy_drama(&conn, tmp.path()).unwrap(),
            LegacyDramaExport::NothingToExport
        );
        assert!(!tmp.path().join(DRAMA_PLUGIN_ID).exists());

        conn.execute_batch(
            "INSERT INTO drama_projects VALUES ('p1','ws','剧一','desc','t0','t1');
             INSERT INTO drama_episodes VALUES ('e1','p1',2,'第一集','剧本','t0','t1');
             INSERT INTO drama_shots VALUES ('s1','e1',0,'镜头','台词','prompt',NULL,'run',NULL,NULL,'t0','t1');",
        )
        .unwrap();
        let result = export_legacy_drama(&conn, tmp.path()).unwrap();
        let LegacyDramaExport::Exported {
            path,
            projects,
            episodes,
            shots,
        } = result
        else {
            panic!("expected export, got {result:?}");
        };
        assert_eq!((projects, episodes, shots), (1, 1, 1));
        let json: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(json["projects"][0]["title"], "剧一");
        assert_eq!(json["projects"][0]["workspace_id"], "ws");
        assert_eq!(json["episodes"][0]["ordinal"], 2);
        assert_eq!(json["shots"][0]["image_node_id"], Value::Null);
        assert_eq!(json["shots"][0]["image_run_id"], "run");
        assert_eq!(json["shots"][0].as_object().unwrap().len(), 12);

        // 幂等：第二次不覆盖（插件导入后可能改过文件）
        fs::write(&path, "{\"kept\":true}").unwrap();
        assert_eq!(
            export_legacy_drama(&conn, tmp.path()).unwrap(),
            LegacyDramaExport::AlreadyExported
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), "{\"kept\":true}");
        // 表不动
        let left: i64 = conn
            .query_row("SELECT COUNT(*) FROM drama_shots", [], |r| r.get(0))
            .unwrap();
        assert_eq!(left, 1);
    }

    #[test]
    fn missing_tables_are_nothing_to_export() {
        let tmp = TempDir::new().unwrap();
        let conn = Connection::open_in_memory().unwrap();
        assert_eq!(
            export_legacy_drama(&conn, tmp.path()).unwrap(),
            LegacyDramaExport::NothingToExport
        );
    }

    #[test]
    fn works_against_the_real_migrated_schema() {
        let tmp = TempDir::new().unwrap();
        let db = crate::repository::Database::new_in_memory().unwrap();
        let conn = db.connection().unwrap();
        conn.execute(
            "INSERT INTO drama_projects (id, workspace_id, title, created_at, updated_at) VALUES ('p','w','t','a','b')",
            [],
        )
        .unwrap();
        let result = export_legacy_drama(&conn, tmp.path()).unwrap();
        assert!(matches!(
            result,
            LegacyDramaExport::Exported {
                projects: 1,
                episodes: 0,
                shots: 0,
                ..
            }
        ));
    }
}
