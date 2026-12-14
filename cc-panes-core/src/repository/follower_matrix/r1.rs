//! Codex S8b-R 第一轮（docs/123 §8.4a）的回归：交出语句只限只读、触发器 `RAISE(ROLLBACK)`
//! 之后不能在自动提交下再写、提前返回照旧回滚、follower 分页版本号带连接世代。

use super::{desktop_moves_past_window, follower, on_both, Side};
use crate::models::task_binding::TaskBindingQuery;
use crate::repository::{DbWrite, TaskBindingRepository, TxOutcome};
use crate::utils::error::AppError;
use rusqlite::{params, TransactionBehavior};

fn seed(w: &DbWrite<'_>, id: &str) -> rusqlite::Result<usize> {
    w.execute(
        "INSERT INTO mcp_tool_call_stats (tool_name, call_count, last_called_at) VALUES (?1, 1, 'now')",
        params![id],
    )
}

fn names(side: &Side) -> Vec<String> {
    side.desktop
        .connection()
        .unwrap()
        .prepare("SELECT tool_name FROM mcp_tool_call_stats ORDER BY tool_name")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

/// 第 1 条：`with_statement` 交出的语句可以反复执行，所以只收只读语句（两边都拒写语句）。
#[test]
fn with_statement_only_takes_read_only_statements_on_both() {
    on_both(|side| {
        let error = side
            .db
            .write(|w| {
                w.with_statement("DELETE FROM mcp_tool_call_stats", |stmt| stmt.execute([]))
                    .map_err(AppError::from)
            })
            .unwrap_err();
        // 主库：访问层的只读检查；follower：只读闸门（同 `prepare`）。
        let expected = if side.is_follower() {
            "DB_FOLLOWER_SQL_REJECTED"
        } else {
            "DB_ACCESS_WRITE_THROUGH_PREPARE"
        };
        assert_eq!(error.code(), Some(expected), "{}: {error}", side.label);
        assert_eq!(names(side), Vec::<String>::new(), "{}", side.label);
        let n: i64 = side
            .db
            .read(|r| {
                r.with_statement("SELECT COUNT(*) FROM mcp_tool_call_stats", |stmt| {
                    stmt.query_row([], |row| row.get(0))
                })
                .map_err(AppError::from)
            })
            .unwrap();
        assert_eq!(n, 0, "{}", side.label);
    });
}

/// 第 1 条的场景：触发器 `RAISE(ROLLBACK)` 在 follower 的写事务中途把事务结束了。之后同一回调里
/// 的每条写（`execute`、`INSERT … RETURNING` 的 `query_rows`）都被拒、不会在自动提交下落盘，
/// 整个写入报 `DB_FOLLOWER_TX_ENDED`，库里什么都没有。
#[test]
fn raise_rollback_ends_the_follower_write_and_nothing_autocommits_after_it() {
    for via_returning in [false, true] {
        let side = follower();
        side.desktop
            .connection()
            .unwrap()
            .execute_batch(
                "CREATE TRIGGER s8br_boom BEFORE INSERT ON mcp_tool_call_stats
                 WHEN NEW.tool_name = 'boom'
                 BEGIN SELECT RAISE(ROLLBACK, 'boom'); END;",
            )
            .unwrap();
        let mut after = Vec::new();
        let error = side
            .db
            .write(|w| {
                seed(w, "a").map_err(AppError::from)?;
                let boom = if via_returning {
                    w.query_rows(
                        "INSERT INTO mcp_tool_call_stats (tool_name, call_count, last_called_at)
                         VALUES ('boom', 1, 'now') RETURNING tool_name",
                        [],
                        |row| row.get::<_, String>(0),
                    )
                    .map(|_| ())
                } else {
                    seed(w, "boom").map(|_| ())
                };
                assert!(boom.is_err(), "the trigger rolled the transaction back");
                after.push(seed(w, "b").map_err(AppError::from));
                after.push(
                    w.query_rows(
                        "INSERT INTO mcp_tool_call_stats (tool_name, call_count, last_called_at)
                         VALUES ('c', 1, 'now') RETURNING tool_name",
                        [],
                        |row| row.get::<_, String>(0),
                    )
                    .map(|_| 1)
                    .map_err(AppError::from),
                );
                Ok::<_, AppError>(())
            })
            .unwrap_err();
        assert_eq!(error.code(), Some("DB_FOLLOWER_TX_ENDED"), "{error}");
        for later in after {
            assert_eq!(
                later.unwrap_err().code(),
                Some("DB_FOLLOWER_TX_ENDED"),
                "a later write in the same callback must be refused"
            );
        }
        assert!(
            names(&side).is_empty(),
            "nothing landed: {:?}",
            names(&side)
        );
    }
}

/// 第 2 条：`write_tx_outcome` 的 `Rollback` 两边都回滚（原来提前返回、事务随 drop 回滚），
/// 值照样交回；`Commit` 提交。
#[test]
fn write_tx_outcome_rolls_back_or_commits_on_both() {
    on_both(|side| {
        let value = side
            .db
            .write_tx_outcome(TransactionBehavior::Deferred, |w| {
                seed(w, "rolled-back").map_err(AppError::from)?;
                Ok::<_, AppError>(TxOutcome::Rollback(7))
            })
            .unwrap();
        assert_eq!(value, 7, "{}", side.label);
        assert!(names(side).is_empty(), "{}: rolled back", side.label);
        let value = side
            .db
            .write_tx_outcome(TransactionBehavior::Deferred, |w| {
                seed(w, "kept").map_err(AppError::from)?;
                Ok::<_, AppError>(TxOutcome::Commit(8))
            })
            .unwrap();
        assert_eq!(value, 8);
        assert_eq!(names(side), ["kept"], "{}", side.label);
        // 回滚后 follower 仍然可写（不是「事务被提前结束」那种失败）。
        side.db
            .write(|w| seed(w, "again").map_err(AppError::from))
            .unwrap();
        assert_eq!(names(side), ["again", "kept"], "{}", side.label);
    });
}

/// 第 5 条：follower 刷新时换连接（读写 → 只读 → 读写），新连接的计数器从头数；
/// 分页版本号带上连接世代，换过连接的版本号与之前的不同。桌面的版本号格式不变。
#[test]
fn follower_page_revisions_carry_the_connection_generation() {
    let page = |side: &Side| {
        TaskBindingRepository::new(side.db.clone())
            .query(&TaskBindingQuery::default())
            .unwrap()
            .revision
            .unwrap()
    };
    let side = super::leader();
    assert!(!page(&side).contains(":g"), "desktop revision unchanged");

    let side = follower();
    let first = page(&side);
    assert!(first.contains(":g0:"), "{first}");
    desktop_moves_past_window(&side);
    side.db.refresh_follower().unwrap();
    side.desktop
        .connection()
        .unwrap()
        .execute(
            "DELETE FROM schema_migrations WHERE version > ?1",
            [crate::repository::LATEST_SCHEMA_VERSION],
        )
        .unwrap();
    side.db.refresh_follower().unwrap();
    assert_eq!(
        side.db.follower_status().unwrap().access,
        crate::repository::FollowerAccess::ReadWrite
    );
    let second = page(&side);
    assert!(second.contains(":g2:"), "{second}");
    assert_ne!(first, second);
}
