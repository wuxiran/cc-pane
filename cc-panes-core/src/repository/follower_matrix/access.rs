//! `Database::read` / `write` / `write_tx` 本身的契约（与具体仓储无关）。

use super::{desktop_moves_past_window, follower, leader, on_both};
use crate::repository::DbWrite;
use crate::utils::error::AppError;
use rusqlite::{params, OptionalExtension, TransactionBehavior};

fn seed(w: &DbWrite<'_>, id: &str) -> rusqlite::Result<usize> {
    w.execute(
        "INSERT INTO mcp_tool_call_stats (tool_name, call_count, last_called_at) VALUES (?1, 1, 'now')",
        params![id],
    )
}

fn count(side: &super::Side) -> i64 {
    side.desktop
        .connection()
        .unwrap()
        .query_row("SELECT COUNT(*) FROM mcp_tool_call_stats", [], |r| r.get(0))
        .unwrap()
}

#[test]
fn reads_and_writes_work_on_both_and_land_in_the_file() {
    on_both(|side| {
        side.db
            .write(|w| seed(w, "a").map_err(AppError::from))
            .unwrap();
        assert_eq!(count(side), 1, "{}", side.label);
        let id: String = side
            .db
            .read(|r| {
                r.query_row("SELECT tool_name FROM mcp_tool_call_stats", [], |row| {
                    row.get(0)
                })
                .map_err(AppError::from)
            })
            .unwrap();
        assert_eq!(id, "a");
    });
}

#[test]
fn no_rows_stays_a_rusqlite_error_on_both() {
    on_both(|side| {
        let missing: Option<String> = side
            .db
            .read(|r| {
                r.query_row(
                    "SELECT tool_name FROM mcp_tool_call_stats WHERE tool_name = 'x'",
                    [],
                    |row| row.get(0),
                )
                .optional()
                .map_err(|e| e.to_string())
            })
            .unwrap();
        assert_eq!(missing, None, "{}", side.label);
        let raw = side
            .db
            .read(|r| {
                Ok::<_, String>(r.query_row(
                    "SELECT tool_name FROM mcp_tool_call_stats WHERE tool_name = 'x'",
                    [],
                    |row| row.get::<_, String>(0),
                ))
            })
            .unwrap();
        assert!(matches!(raw, Err(rusqlite::Error::QueryReturnedNoRows)));
    });
}

#[test]
fn prepare_refuses_write_statements_on_both() {
    on_both(|side| {
        let error = side
            .db
            .write(|w| {
                w.prepare("DELETE FROM mcp_tool_call_stats")
                    .map(|_| ())
                    .map_err(AppError::from)
            })
            .unwrap_err();
        let expected = if side.is_follower() {
            "DB_FOLLOWER_SQL_REJECTED"
        } else {
            "DB_ACCESS_WRITE_THROUGH_PREPARE"
        };
        assert_eq!(error.code(), Some(expected), "{}: {error}", side.label);
    });
}

#[test]
fn follower_write_is_one_transaction_that_rolls_back_on_callback_error() {
    let side = follower();
    let error = side
        .db
        .write(|w| {
            seed(w, "a").map_err(|e| e.to_string())?;
            Err::<(), _>("boom".to_string())
        })
        .unwrap_err();
    assert_eq!(error, "boom");
    assert_eq!(count(&side), 0);
}

#[test]
fn leader_write_keeps_autocommit_and_write_tx_rolls_back() {
    let side = leader();
    // `write` on the desktop is the old per-statement autocommit: unchanged behaviour.
    let _ = side.db.write(|w| {
        seed(w, "a").map_err(|e| e.to_string())?;
        Err::<(), _>("boom".to_string())
    });
    assert_eq!(count(&side), 1);
    let error = side
        .db
        .write_tx(TransactionBehavior::Deferred, |w| {
            seed(w, "b").map_err(|e| e.to_string())?;
            Err::<(), _>("boom".to_string())
        })
        .unwrap_err();
    assert_eq!(error, "boom");
    assert_eq!(count(&side), 1);
    side.db
        .write_tx(TransactionBehavior::Immediate, |w| {
            seed(w, "c").map_err(|e| e.to_string())
        })
        .unwrap();
    assert_eq!(count(&side), 2);
}

#[test]
fn follower_write_rechecks_the_window_inside_the_transaction() {
    let side = follower();
    desktop_moves_past_window(&side);
    let mut ran = false;
    let error = side
        .db
        .write(|w| {
            ran = true;
            seed(w, "a").map_err(AppError::from)
        })
        .unwrap_err();
    assert_eq!(error.code(), Some("DB_SCHEMA_OUT_OF_WINDOW"), "{error}");
    assert!(!ran);
    assert_eq!(count(&side), 0);
    // String-typed repositories see the same code in the text.
    let text = side
        .db
        .write_tx(TransactionBehavior::Deferred, |w| {
            seed(w, "b").map_err(|e| e.to_string())
        })
        .unwrap_err();
    assert!(text.contains("DB_FOLLOWER_READ_ONLY"), "{text}");
}

#[test]
fn follower_rejects_nested_access_and_held_statements() {
    let side = follower();
    let nested = side
        .db
        .read(|_| side.db.read(|_| Ok::<_, AppError>(())))
        .unwrap_err();
    assert_eq!(nested.code(), Some("DB_FOLLOWER_REENTRANT"), "{nested}");
    let held = side
        .db
        .read(|r| {
            let _stmt = r.prepare("SELECT tool_name FROM mcp_tool_call_stats")?;
            r.query_row("SELECT 1", [], |row| row.get::<_, i64>(0))
                .map_err(AppError::from)
        })
        .unwrap_err();
    assert_eq!(held.code(), Some("DB_FOLLOWER_REENTRANT"), "{held}");
    // Once the statement is dropped the handle is free again.
    side.db
        .read(|r| {
            {
                let mut stmt = r.prepare("SELECT tool_name FROM mcp_tool_call_stats")?;
                let _ = stmt.query_map([], |row| row.get::<_, String>(0))?.count();
            }
            r.query_row("SELECT 1", [], |row| row.get::<_, i64>(0))
                .map_err(AppError::from)
        })
        .unwrap();
}

#[test]
fn follower_gate_errors_keep_their_code() {
    let side = follower();
    let error = side
        .db
        .write(|w| {
            w.execute("PRAGMA query_only = OFF", [])
                .map_err(AppError::from)
        })
        .unwrap_err();
    assert_eq!(error.code(), Some("DB_FOLLOWER_SQL_REJECTED"), "{error}");
    let text = side
        .db
        .read(|r| {
            r.query_rows(
                "DELETE FROM mcp_tool_call_stats RETURNING tool_name",
                [],
                |row| row.get::<_, String>(0),
            )
            .map_err(|e| e.to_string())
        })
        .unwrap_err();
    assert!(text.contains("DB_FOLLOWER_SQL_REJECTED"), "{text}");
}

#[test]
fn read_snapshot_sees_one_snapshot_on_both() {
    on_both(|side| {
        side.db
            .write(|w| seed(w, "a").map_err(AppError::from))
            .unwrap();
        let (before, after, version_before, version_after) = side
            .db
            .read_snapshot(|r| {
                let version_before = r.data_version()?;
                let before: i64 =
                    r.query_row("SELECT COUNT(*) FROM mcp_tool_call_stats", [], |row| {
                        row.get(0)
                    })?;
                // Another connection commits in the middle of the snapshot.
                let other = rusqlite::Connection::open(side.desktop_path()).unwrap();
                other
                    .execute(
                        "INSERT INTO mcp_tool_call_stats (tool_name, call_count, last_called_at) VALUES ('b', 1, 'now')",
                        [],
                    )
                    .unwrap();
                let after: i64 =
                    r.query_row("SELECT COUNT(*) FROM mcp_tool_call_stats", [], |row| {
                        row.get(0)
                    })?;
                Ok::<_, AppError>((before, after, version_before, r.data_version()?))
            })
            .unwrap();
        assert_eq!((before, after), (1, 1), "{}", side.label);
        assert_eq!(version_before, version_after, "{}", side.label);
        // Outside the snapshot the commit is visible and the version moved.
        let (now, version_now) = side
            .db
            .read(|r| {
                let n: i64 =
                    r.query_row("SELECT COUNT(*) FROM mcp_tool_call_stats", [], |row| {
                        row.get(0)
                    })?;
                Ok::<_, AppError>((n, r.data_version()?))
            })
            .unwrap();
        assert_eq!(now, 2, "{}", side.label);
        assert_ne!(version_now, version_before, "{}", side.label);
    });
}

#[test]
fn execute_batch_is_desktop_only() {
    let side = leader();
    side.db
        .write(|w| {
            w.execute_batch("CREATE TEMP TABLE scratch(x); DROP TABLE scratch;")
                .map_err(AppError::from)
        })
        .unwrap();
    let side = follower();
    let error = side
        .db
        .write(|w| {
            w.execute_batch("DELETE FROM mcp_tool_call_stats")
                .map_err(AppError::from)
        })
        .unwrap_err();
    assert_eq!(error.code(), Some("DB_FOLLOWER_SQL_REJECTED"), "{error}");
}
