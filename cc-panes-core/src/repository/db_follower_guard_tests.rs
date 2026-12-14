//! follower 入口的防护（Codex S2 第三轮 1–6 条）：没有裸连接、panic 安全、重入、
//! 事务被提前结束、空主库、提交后清理失败。

use super::*;
use std::panic::{catch_unwind, AssertUnwindSafe};
use tempfile::TempDir;

fn writable_follower() -> (TempDir, PathBuf, FollowerDatabase) {
    let dir = TempDir::new().expect("temp dir");
    let path = dir.path().join("data.db");
    drop(Database::new(path.clone()).expect("desktop creates the db"));
    let follower =
        Database::open_follower_with(&path, FollowerOptions::new(1..=LATEST_SCHEMA_VERSION))
            .expect("open");
    assert_eq!(follower.access, FollowerAccess::ReadWrite);
    (dir, path, follower)
}

const INSERT: &str =
    "INSERT INTO todos (id, title, created_at, updated_at) VALUES (?1, 't', 'now', 'now')";

fn insert(tx: &FollowerTx<'_>, id: &str) -> Result<usize, AppError> {
    tx.execute(INSERT, [id])
}

fn todo_ids(path: &Path) -> Vec<String> {
    let conn = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
        .expect("inspect");
    let mut stmt = conn
        .prepare("SELECT id FROM todos ORDER BY id")
        .expect("prepare");
    stmt.query_map([], |row| row.get(0))
        .expect("query")
        .map(|id| id.expect("id"))
        .collect()
}

/// 绕过公开 API 看连接内部（锁中毒也照拿）。
fn raw_query_only(db: &Database) -> i64 {
    let conn = db.conn.lock().unwrap_or_else(|p| p.into_inner());
    conn.query_row("PRAGMA query_only", [], |row| row.get(0))
        .expect("query_only")
}

fn access(db: &Database) -> FollowerAccess {
    db.follower_status().expect("follower").access
}

const VERIFICATION_FAILED: FollowerAccess =
    FollowerAccess::ReadOnly(ReadOnlyReason::VerificationFailed);

// ---- 1. 没有裸连接 ----

#[test]
fn followers_do_not_hand_out_the_raw_connection() {
    let (_dir, _path, follower) = writable_follower();
    let error = follower.database.connection().expect_err("must refuse");
    assert_eq!(error.code(), Some("DB_FOLLOWER_RAW_CONNECTION"));
    // 桌面（非 follower）不受影响。
    let desktop = Database::new_in_memory().expect("db");
    let _conn = desktop.connection().expect("desktop keeps connection()");
}

#[test]
fn follower_read_only_runs_single_read_only_queries() {
    let (_dir, path, follower) = writable_follower();
    let count = follower
        .database
        .follower_read(|r| {
            r.query_row("SELECT COUNT(*) FROM todos", [], |row| row.get::<_, i64>(0))
        })
        .expect("read");
    assert_eq!(count, 0);
    for sql in [
        "PRAGMA query_only = OFF",
        "PRAGMA wal_checkpoint(TRUNCATE)",
        "INSERT INTO todos (id, title, created_at, updated_at) VALUES ('x', 't', 'now', 'now')",
        "SELECT 1; DELETE FROM todos",
        "ATTACH DATABASE ':memory:' AS other",
        "WITH x AS (SELECT 1) DELETE FROM todos",
        "BEGIN",
    ] {
        let error = follower
            .database
            .follower_read(|r| r.query_rows(sql, [], |row| row.get::<_, i64>(0)))
            .expect_err(sql);
        let error = AppError::from(error);
        assert_eq!(
            error.code(),
            Some("DB_FOLLOWER_SQL_REJECTED"),
            "{sql}: {}",
            error.message()
        );
    }
    assert_eq!(raw_query_only(&follower.database), 1);
    assert!(todo_ids(&path).is_empty());
}

#[test]
fn write_handle_refuses_pragmas_and_transaction_control() {
    let (_dir, path, follower) = writable_follower();
    for sql in [
        "PRAGMA query_only = OFF",
        "PRAGMA wal_checkpoint",
        "COMMIT",
        "ROLLBACK",
        "SAVEPOINT s",
        "CREATE TABLE extra (x)",
        "INSERT OR ROLLBACK INTO todos (id, title, created_at, updated_at) VALUES ('x', 't', 'now', 'now')",
        "INSERT OR FAIL INTO todos (id, title, created_at, updated_at) VALUES ('x', 't', 'now', 'now')",
        "UPDATE OR ROLLBACK todos SET title = 'x'",
        "INSERT INTO todos (id, title, created_at, updated_at) VALUES ('y', 't', 'now', 'now'); DELETE FROM todos",
    ] {
        let error = follower
            .database
            .follower_write_tx(|tx| tx.execute(sql, []))
            .expect_err(sql);
        match error {
            FollowerWriteError::Writer(inner) => {
                assert_eq!(inner.code(), Some("DB_FOLLOWER_SQL_REJECTED"), "{sql}")
            }
            other => panic!("{sql}: {other:?}"),
        }
    }
    // 字符串里的关键字不算。
    follower
        .database
        .follower_write_tx(|tx| {
            tx.execute(
                "INSERT INTO todos (id, title, created_at, updated_at) VALUES ('z', 'or rollback; pragma', 'now', 'now')",
                [],
            )
        })
        .expect("keywords inside literals are fine");
    assert_eq!(todo_ids(&path), vec!["z".to_string()]);
    assert_eq!(access(&follower.database), FollowerAccess::ReadWrite);
}

#[test]
fn sql_gate_lexes_comments_quotes_and_trailing_semicolons() {
    use super::sql::{check, SqlRejection, READ_KEYWORDS, WRITE_KEYWORDS};
    assert_eq!(check("/* PRAGMA */ SELECT 1", READ_KEYWORDS), Ok(()));
    assert_eq!(check("SELECT 1;  -- trailing\n ;", READ_KEYWORDS), Ok(()));
    assert_eq!(
        check("-- SELECT\nPRAGMA query_only = OFF", READ_KEYWORDS),
        Err(SqlRejection::Keyword("PRAGMA".to_string()))
    );
    assert_eq!(
        check("SELECT 1; /* hidden */ PRAGMA x", READ_KEYWORDS),
        Err(SqlRejection::MultipleStatements)
    );
    assert_eq!(check("   ", READ_KEYWORDS), Err(SqlRejection::Empty));
    // 带引号的标识符里的关键字不算。
    assert_eq!(
        check(
            "UPDATE \"or\" SET [rollback] = 'x;y' WHERE `fail` = 1",
            WRITE_KEYWORDS
        ),
        Ok(())
    );
    assert_eq!(
        check("insert or rollback into t values (1)", WRITE_KEYWORDS),
        Err(SqlRejection::ConflictClause("ROLLBACK"))
    );
    assert_eq!(
        check(
            "REPLACE INTO t VALUES ('it''s; OR ROLLBACK')",
            WRITE_KEYWORDS
        ),
        Ok(())
    );
}

// ---- 2. panic 安全 ----

#[test]
fn panicking_writer_rolls_back_restores_query_only_and_fails_closed() {
    let (_dir, path, follower) = writable_follower();
    let db = &follower.database;
    let result = catch_unwind(AssertUnwindSafe(|| {
        db.follower_write_tx(|tx| -> Result<(), AppError> {
            insert(tx, "half")?;
            panic!("writer bug");
        })
    }));
    assert!(result.is_err(), "the panic propagates");
    assert!(
        todo_ids(&path).is_empty(),
        "the half-done write was rolled back"
    );
    assert_eq!(
        raw_query_only(db),
        1,
        "query_only restored during unwinding"
    );
    assert_eq!(access(db), VERIFICATION_FAILED);

    assert!(matches!(
        db.follower_write_tx(|tx| insert(tx, "later")),
        Err(FollowerWriteError::Poisoned)
    ));
    let error = db
        .refresh_follower()
        .expect_err("poisoned follower cannot refresh");
    assert_eq!(error.code(), Some("DB_FOLLOWER_POISONED"));
    assert_eq!(access(db), VERIFICATION_FAILED);
}

/// 只有 refresh 碰到中毒锁（之前没人标记过）时，refresh 自己也要标 `VerificationFailed`。
#[test]
fn refresh_on_a_poisoned_lock_marks_verification_failed() {
    let (_dir, _path, follower) = writable_follower();
    let db = &follower.database;
    let _ = catch_unwind(AssertUnwindSafe(|| {
        let _guard = db.conn.lock().expect("lock");
        panic!("poison the lock without going through follower_write_tx");
    }));
    assert_eq!(access(db), FollowerAccess::ReadWrite);
    db.refresh_follower().expect_err("poisoned");
    assert_eq!(access(db), VERIFICATION_FAILED);
}

// ---- 3. 重入 ----

#[test]
fn reentrant_calls_return_a_typed_error_instead_of_deadlocking() {
    let (_dir, path, follower) = writable_follower();
    let db = &follower.database;
    db.follower_write_tx(|tx| {
        assert!(matches!(
            db.follower_write_tx(|inner| insert(inner, "nested")),
            Err(FollowerWriteError::Reentrant)
        ));
        assert!(matches!(
            db.follower_read(|r| r.query_row("SELECT 1", [], |row| row.get::<_, i64>(0))),
            Err(FollowerWriteError::Reentrant)
        ));
        assert_eq!(
            db.refresh_follower().expect_err("reentrant").code(),
            Some("DB_FOLLOWER_REENTRANT")
        );
        assert_eq!(
            db.read_schema_version().expect_err("reentrant").code(),
            Some("DB_FOLLOWER_REENTRANT")
        );
        db.connection().expect_err("no raw connection");
        insert(tx, "outer")
    })
    .expect("outer write commits");
    assert_eq!(todo_ids(&path), vec!["outer".to_string()]);
    // 登记在回调结束后清掉，之后照常可用。
    db.follower_write_tx(|tx| insert(tx, "after"))
        .expect("not reentrant any more");
}

// ---- 4. 事务被提前结束 ----

/// 触发器 `RAISE(ROLLBACK)` 结束了外层事务：之后的语句被拒（不会在自动提交下写进去），
/// 整个写入报 `TransactionEnded`，follower 标为 `VerificationFailed`。
#[test]
fn a_transaction_ended_by_the_schema_cannot_be_continued_in_autocommit() {
    let (_dir, path, follower) = writable_follower();
    Connection::open(&path)
        .expect("desktop")
        .execute_batch(
            "CREATE TRIGGER boom BEFORE INSERT ON todos WHEN NEW.id = 'boom'
             BEGIN SELECT RAISE(ROLLBACK, 'boom'); END;",
        )
        .expect("trigger");
    let error = follower
        .database
        .follower_write_tx(|tx| {
            insert(tx, "first")?;
            let ended = insert(tx, "boom").expect_err("trigger ends the transaction");
            assert_eq!(ended.code(), Some("DB_FOLLOWER_TX_ENDED"));
            // 回退路径：不得在自动提交下写进去。
            let fallback = insert(tx, "fallback").expect_err("handle is dead");
            assert_eq!(fallback.code(), Some("DB_FOLLOWER_TX_ENDED"));
            Ok(())
        })
        .expect_err("must report the early end");
    assert!(
        matches!(error, FollowerWriteError::TransactionEnded),
        "{error:?}"
    );
    assert!(!error.committed());
    assert!(todo_ids(&path).is_empty(), "{:?}", todo_ids(&path));
    assert_eq!(access(&follower.database), VERIFICATION_FAILED);
    assert_eq!(raw_query_only(&follower.database), 1);
}

/// Codex 的复现：`INSERT OR ROLLBACK` 撞主键结束事务，回退的 UPDATE 自动提交。
/// 受限句柄直接拒掉 `OR ROLLBACK`，事务不会被结束，回退的 UPDATE 仍在受检事务里。
#[test]
fn or_rollback_is_refused_so_the_fallback_stays_inside_the_checked_transaction() {
    let (_dir, path, follower) = writable_follower();
    follower
        .database
        .follower_write_tx(|tx| insert(tx, "dup"))
        .expect("seed");
    follower
        .database
        .follower_write_tx(|tx| {
            let refused = tx
                .execute(
                    "INSERT OR ROLLBACK INTO todos (id, title, created_at, updated_at) VALUES ('dup', 't', 'now', 'now')",
                    [],
                )
                .expect_err("OR ROLLBACK refused");
            assert_eq!(refused.code(), Some("DB_FOLLOWER_SQL_REJECTED"));
            tx.execute("UPDATE todos SET title = 'fallback' WHERE id = 'dup'", [])
        })
        .expect("fallback commits inside the checked transaction");
    assert_eq!(todo_ids(&path), vec!["dup".to_string()]);
    assert_eq!(access(&follower.database), FollowerAccess::ReadWrite);
}

// ---- 5. 空主库 ----

/// 主库 0 字节、`-wal` 非空：SQLite 读第一页 schema 时会删掉 WAL（只读也会）。
/// 在探测之前就拒绝，WAL 原样保留。
#[test]
fn empty_main_file_with_a_wal_is_refused_before_probing() {
    let (_dir, path, follower) = writable_follower();
    drop(follower);
    let copy_dir = TempDir::new().expect("copy dir");
    let copy = copy_dir.path().join("data.db");
    {
        let writer = Connection::open(&path).expect("writer");
        writer
            .query_row("PRAGMA wal_autocheckpoint = 0", [], |row| {
                row.get::<_, i64>(0)
            })
            .expect("no autocheckpoint");
        writer
            .execute(&INSERT.replace("?1", "'w'"), [])
            .expect("write");
        std::fs::copy(
            format!("{}-wal", path.display()),
            format!("{}-wal", copy.display()),
        )
        .expect("copy wal");
    }
    std::fs::File::create(&copy).expect("zero-byte main file");
    let wal = PathBuf::from(format!("{}-wal", copy.display()));
    let before = std::fs::read(&wal).expect("wal");
    assert!(!before.is_empty());

    for window in [
        1..=LATEST_SCHEMA_VERSION,
        LATEST_SCHEMA_VERSION + 1..=LATEST_SCHEMA_VERSION + 1,
    ] {
        let error = Database::open_follower_with(
            &copy,
            FollowerOptions {
                window,
                when_older: WhenOlder::ReadOnly,
                platform: HostPlatform::default(),
            },
        )
        .err()
        .expect("must refuse");
        assert_eq!(
            error,
            FollowerOpenError::EmptyMainFile { path: copy.clone() }
        );
        assert_eq!(error.code(), "DB_FOLLOWER_EMPTY_MAIN");
        assert_eq!(std::fs::read(&wal).expect("wal kept"), before);
    }
}

// ---- 6. 已提交但清理失败 ----

#[test]
fn cleanup_failure_after_commit_is_reported_as_committed() {
    let (_dir, path, follower) = writable_follower();
    let db = &follower.database;
    let error = super::write::fail_restore_once(|| db.follower_write_tx(|tx| insert(tx, "kept")))
        .expect_err("cleanup failed");
    assert!(
        matches!(error, FollowerWriteError::CommittedButCleanupFailed(_)),
        "{error:?}"
    );
    assert!(error.committed());
    assert_eq!(
        AppError::from(error).code(),
        Some("DB_FOLLOWER_CLEANUP_FAILED")
    );
    assert_eq!(
        todo_ids(&path),
        vec!["kept".to_string()],
        "the write did commit"
    );
    assert_eq!(access(db), VERIFICATION_FAILED);
}

/// 回调出错的路径上清理失败：返回回调的错误，但 follower 同样标为不可写。
#[test]
fn cleanup_failure_on_an_error_path_still_fails_closed() {
    let (_dir, path, follower) = writable_follower();
    let db = &follower.database;
    let error = super::write::fail_restore_once(|| {
        db.follower_write_tx(|tx| -> Result<(), AppError> {
            insert(tx, "gone")?;
            Err(AppError::from("writer gave up".to_string()))
        })
    })
    .expect_err("writer error");
    assert!(matches!(error, FollowerWriteError::Writer(_)), "{error:?}");
    assert!(!error.committed());
    assert!(todo_ids(&path).is_empty());
    assert_eq!(access(db), VERIFICATION_FAILED);
}

// ---- 第四轮：句柄内的重入、refresh 恢复 query_only、回滚失败、错误码一致 ----

/// 在 `to_sql` 里用同一个写句柄再跑一条语句的参数（rusqlite 在语句操作里面才转换参数）。
struct ReenteringParam<'a, 'b> {
    tx: &'a FollowerTx<'b>,
    nested: std::cell::RefCell<Option<Result<usize, AppError>>>,
}

impl rusqlite::ToSql for ReenteringParam<'_, '_> {
    fn to_sql(&self) -> rusqlite::Result<rusqlite::types::ToSqlOutput<'_>> {
        *self.nested.borrow_mut() = Some(insert(self.tx, "nested-from-to-sql"));
        Ok(rusqlite::types::ToSqlOutput::from("outer"))
    }
}

fn assert_reentrant<T: std::fmt::Debug>(result: Option<Result<T, AppError>>) {
    let error = result
        .expect("nested call happened")
        .expect_err("nested call refused");
    assert_eq!(
        error.code(),
        Some("DB_FOLLOWER_REENTRANT"),
        "{}",
        error.message()
    );
}

#[test]
fn a_to_sql_impl_cannot_run_a_nested_statement_on_the_handle() {
    let (_dir, path, follower) = writable_follower();
    follower
        .database
        .follower_write_tx(|tx| {
            let param = ReenteringParam {
                tx,
                nested: std::cell::RefCell::new(None),
            };
            tx.execute(INSERT, [&param as &dyn rusqlite::ToSql])?;
            assert_reentrant(param.nested.take());
            // 外层结束后句柄照常可用。
            insert(tx, "after")
        })
        .expect("outer write commits");
    assert_eq!(
        todo_ids(&path),
        vec!["after".to_string(), "outer".to_string()]
    );
}

#[test]
fn a_row_mapper_cannot_run_a_nested_statement_on_the_write_handle() {
    let (_dir, path, follower) = writable_follower();
    follower
        .database
        .follower_write_tx(|tx| {
            let mut nested = None;
            let one = tx.query_row("SELECT 1", [], |row| {
                nested = Some(insert(tx, "nested-from-mapper"));
                row.get::<_, i64>(0)
            })?;
            assert_eq!(one, 1);
            assert_reentrant(nested);
            Ok(())
        })
        .expect("outer write commits");
    assert!(todo_ids(&path).is_empty());
}

#[test]
fn a_row_mapper_cannot_run_a_nested_query_on_the_reader() {
    let (_dir, _path, follower) = writable_follower();
    follower
        .database
        .follower_read(|r| {
            let mut nested = None;
            let rows = r.query_rows("SELECT 1 UNION ALL SELECT 2", [], |row| {
                nested = Some(r.query_row("SELECT 3", [], |inner| inner.get::<_, i64>(0)));
                row.get::<_, i64>(0)
            })?;
            assert_eq!(rows, vec![1, 2]);
            assert_reentrant(nested);
            let mut nested_optional = None;
            let found = r.query_row_optional("SELECT 5", [], |row| {
                nested_optional =
                    Some(r.query_rows("SELECT 6", [], |inner| inner.get::<_, i64>(0)));
                row.get::<_, i64>(0)
            })?;
            assert_eq!(found, Some(5));
            assert_reentrant(nested_optional);
            // panic 的映射也会复位标记。
            let panicked = catch_unwind(AssertUnwindSafe(|| {
                r.query_row("SELECT 1", [], |_| -> rusqlite::Result<i64> {
                    panic!("mapper bug")
                })
            }));
            assert!(panicked.is_err());
            assert_eq!(r.query_row("SELECT 4", [], |row| row.get::<_, i64>(0))?, 4);
            Ok(())
        })
        .expect("read");
}

/// `CommittedButCleanupFailed` 之后句柄还是 `query_only = OFF`；成功的 refresh 必须先恢复它
/// 再报读写。
#[test]
fn refresh_after_a_cleanup_failure_restores_query_only() {
    let (_dir, _path, follower) = writable_follower();
    let db = &follower.database;
    let error = super::write::fail_restore_once(|| db.follower_write_tx(|tx| insert(tx, "kept")))
        .expect_err("cleanup failed");
    assert!(error.committed());
    assert_eq!(raw_query_only(db), 0, "cleanup really failed");
    let status = db.refresh_follower().expect("refresh").expect("follower");
    assert_eq!(status.access, FollowerAccess::ReadWrite);
    assert_eq!(raw_query_only(db), 1, "refresh re-asserted query_only");
}

#[test]
fn a_failed_rollback_marks_the_follower_not_writable() {
    use super::write::{fail_rollback_once, RollbackFailure};
    for mode in [
        RollbackFailure::ErrorAfterRollingBack,
        RollbackFailure::OkButStillActive,
    ] {
        let (_dir, _path, follower) = writable_follower();
        let db = &follower.database;
        let error = fail_rollback_once(mode, || {
            db.follower_write_tx(|tx| -> Result<(), AppError> {
                insert(tx, "x")?;
                Err(AppError::from("writer gave up".to_string()))
            })
        })
        .expect_err("writer error");
        assert!(
            matches!(error, FollowerWriteError::Writer(_)),
            "{mode:?}: {error:?}"
        );
        assert_eq!(access(db), VERIFICATION_FAILED, "{mode:?}");
    }
}

#[test]
fn writer_error_codes_match_their_app_error_conversion() {
    let coded = FollowerWriteError::Writer(AppError::coded("SPEC_NOT_FOUND", "gone"));
    assert_eq!(coded.code(), "SPEC_NOT_FOUND");
    assert_eq!(AppError::from(coded).code(), Some("SPEC_NOT_FOUND"));

    let plain = FollowerWriteError::Writer(AppError::from("plain".to_string()));
    assert_eq!(plain.code(), "DB_FOLLOWER_WRITE_FAILED");
    let converted = AppError::from(plain);
    assert_eq!(converted.code(), Some("DB_FOLLOWER_WRITE_FAILED"));
    assert!(
        converted.message().contains("plain"),
        "{}",
        converted.message()
    );
}
