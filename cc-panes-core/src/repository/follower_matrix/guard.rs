//! 护栏：已改造的仓储不得再直接调 `Database::connection()`、也不得自己开事务
//! （follower 上两者都会失败；事务改用 `Database::write_tx`）。只看 `#[cfg(test)]` 之前的代码。

/// 已改造的仓储源码。新改造一个仓储就加进来。
const CONVERTED: &[(&str, &str)] = &[("todo_repo.rs", include_str!("../todo_repo.rs"))];

const FORBIDDEN: &[&str] = &[
    "connection()",
    ".transaction(",
    ".unchecked_transaction(",
    ".transaction_with_behavior(",
    "execute_batch(",
    "rusqlite::Connection",
    "&Connection",
];

fn production_part(source: &str) -> &str {
    source.split("#[cfg(test)]").next().unwrap_or(source)
}

#[test]
fn converted_repositories_do_not_touch_the_raw_connection() {
    let mut offenders = Vec::new();
    for (file, source) in CONVERTED {
        for (no, line) in production_part(source).lines().enumerate() {
            let code = line.split("//").next().unwrap_or("");
            for needle in FORBIDDEN {
                if code.contains(needle) {
                    offenders.push(format!("{file}:{}: {}", no + 1, line.trim()));
                }
            }
        }
    }
    assert!(
        offenders.is_empty(),
        "raw connection use:\n{}",
        offenders.join("\n")
    );
}

#[test]
fn guard_sees_a_planted_violation() {
    let planted = "fn f(db: &Database) { let c = db.connection()?; }\n#[cfg(test)]\nmod t {}";
    assert!(production_part(planted).contains("connection()"));
    let only_test = "fn f() {}\n#[cfg(test)]\nmod t { fn g() { db.connection(); } }";
    assert!(!production_part(only_test).contains("connection()"));
}
