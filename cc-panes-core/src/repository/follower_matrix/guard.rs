//! 护栏：已改造的仓储不得再直接调 `Database::connection()`、也不得自己开事务
//! （follower 上两者都会失败；事务改用 `Database::write_tx`）。只看 `#[cfg(test)]` 之前的代码。

/// 已改造的仓储源码。新改造一个仓储就加进来。
const CONVERTED: &[(&str, &str)] = &[
    ("ai_panel_repo.rs", include_str!("../ai_panel_repo.rs")),
    ("history_repo.rs", include_str!("../history_repo.rs")),
    ("mesh_peer_repo.rs", include_str!("../mesh_peer_repo.rs")),
    (
        "layout_snapshot_repo.rs",
        include_str!("../layout_snapshot_repo.rs"),
    ),
    (
        "session_index_repo.rs",
        include_str!("../session_index_repo.rs"),
    ),
    (
        "usage_stats_repo.rs",
        include_str!("../usage_stats_repo.rs"),
    ),
    (
        "mcp_tool_call_stats_repo.rs",
        include_str!("../mcp_tool_call_stats_repo.rs"),
    ),
    ("plan_repo.rs", include_str!("../plan_repo.rs")),
    ("project_repo.rs", include_str!("../project_repo.rs")),
    ("runner_repo.rs", include_str!("../runner_repo.rs")),
    (
        "session_restore_repo.rs",
        include_str!("../session_restore_repo.rs"),
    ),
    ("spec_repo.rs", include_str!("../spec_repo.rs")),
    (
        "task_binding_query_snapshot.rs",
        include_str!("../task_binding_query_snapshot.rs"),
    ),
    (
        "task_binding_repo.rs",
        include_str!("../task_binding_repo.rs"),
    ),
    (
        "task_binding_write_tx.rs",
        include_str!("../task_binding_write_tx.rs"),
    ),
    (
        "task_completion_repo.rs",
        include_str!("../task_completion_repo.rs"),
    ),
    (
        "task_queue_repository.rs",
        include_str!("../task_queue_repository.rs"),
    ),
    ("todo_repo.rs", include_str!("../todo_repo.rs")),
    ("workbench_repo.rs", include_str!("../workbench_repo.rs")),
    ("workflow_repo.rs", include_str!("../workflow_repo.rs")),
];

const FORBIDDEN: &[&str] = &[
    "connection()",
    ".transaction(",
    ".unchecked_transaction(",
    ".transaction_with_behavior(",
    "rusqlite::Connection",
    "&Connection",
    // 跳过访问层、直接拿 follower 的语句（Codex S8b-R 第一轮第 1 条）。
    "with_statement_raw",
    "follower_write_tx(",
    "follower_read(",
];

/// Everything before the `#[cfg(test)] mod …` block.
fn production_part(source: &str) -> &str {
    source
        .split("\n#[cfg(test)]\nmod ")
        .next()
        .unwrap_or(source)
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
    // A `#[cfg(test)]` item that is not the test module does not end the scan.
    let planted = "#[cfg(test)]\n#[path = \"x.rs\"]\nmod x;\nfn f() { db.connection(); }\n#[cfg(test)]\nmod t {}";
    assert!(production_part(planted).contains("connection()"));
    let only_test = "fn f() {}\n#[cfg(test)]\nmod t { fn g() { db.connection(); } }";
    assert!(!production_part(only_test).contains("connection()"));
}
