//! crate 边界护栏（docs/123 Q8）：本 crate 的依赖闭包里不能有 tauri。
//!
//! 按工作区 `Cargo.lock` 从本 crate 出发走依赖图（含 dev 依赖——锁文件不区分，偏保守），
//! 闭包里出现 `tauri*`、`wry`、`tao` 或桌面 crate `cc-panes` 即失败。直接依赖与经
//! core 等间接引入的都算。
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::Path;

const CRATE_NAME: &str = "cc-panes-orchestrator";

fn workspace_root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("crate dir has a parent (workspace root)")
}

/// `Cargo.lock` → 包名 → 直接依赖的包名。同名多版本合并成一个节点（只会让闭包更大，偏保守）。
fn lock_graph(lock: &str) -> BTreeMap<String, BTreeSet<String>> {
    let mut graph: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut current: Option<String> = None;
    let mut in_deps = false;
    for line in lock.lines() {
        let line = line.trim();
        if line == "[[package]]" {
            current = None;
            in_deps = false;
        } else if let Some(name) = line
            .strip_prefix("name = \"")
            .and_then(|rest| rest.strip_suffix('"'))
        {
            current = Some(name.to_string());
            graph.entry(name.to_string()).or_default();
        } else if line == "dependencies = [" {
            in_deps = true;
        } else if in_deps && line == "]" {
            in_deps = false;
        } else if in_deps {
            // ` "name"`、` "name 1.2.3"` 或 ` "name 1.2.3 (registry+...)"`
            let entry = line.trim_end_matches(',').trim_matches('"');
            let dep = entry.split_whitespace().next().unwrap_or_default();
            if let (Some(package), false) = (&current, dep.is_empty()) {
                graph
                    .entry(package.clone())
                    .or_default()
                    .insert(dep.to_string());
            }
        }
    }
    graph
}

fn dependency_closure(graph: &BTreeMap<String, BTreeSet<String>>, root: &str) -> BTreeSet<String> {
    let mut seen = BTreeSet::new();
    let mut queue = VecDeque::from([root.to_string()]);
    while let Some(name) = queue.pop_front() {
        if let Some(deps) = graph.get(&name) {
            for dep in deps {
                if seen.insert(dep.clone()) {
                    queue.push_back(dep.clone());
                }
            }
        }
    }
    seen
}

fn is_desktop_only(package: &str) -> bool {
    package.starts_with("tauri") || matches!(package, "wry" | "tao" | "cc-panes")
}

fn forbidden_in_closure(lock: &str) -> Vec<String> {
    let graph = lock_graph(lock);
    assert!(
        graph.contains_key(CRATE_NAME),
        "Cargo.lock 里没有 `{CRATE_NAME}`：护栏没有看到本 crate"
    );
    dependency_closure(&graph, CRATE_NAME)
        .into_iter()
        .filter(|package| is_desktop_only(package))
        .collect()
}

#[test]
fn dependency_closure_has_no_tauri() {
    let lock = std::fs::read_to_string(workspace_root().join("Cargo.lock")).expect("Cargo.lock");
    let graph = lock_graph(&lock);
    let closure = dependency_closure(&graph, CRATE_NAME);
    // 自检：解析确实走到了直接依赖和间接依赖。
    for expected in ["cc-panes-core", "rmcp", "axum", "rusqlite"] {
        assert!(
            closure.contains(expected),
            "依赖闭包解析漏掉了 `{expected}`"
        );
    }
    let forbidden = forbidden_in_closure(&lock);
    assert!(
        forbidden.is_empty(),
        "`{CRATE_NAME}` 的依赖闭包引入了桌面专属包 {forbidden:?}（docs/123 Q8：编排 crate 不依赖 tauri）"
    );
}

#[test]
fn lock_parser_sees_transitive_and_versioned_entries() {
    let lock = r#"
[[package]]
name = "cc-panes-orchestrator"
version = "0.1.0"
dependencies = [
 "middle",
 "other 1.0.0 (registry+https://github.com/rust-lang/crates.io-index)",
]

[[package]]
name = "middle"
version = "0.1.0"
dependencies = [
 "tauri-runtime",
]

[[package]]
name = "other"
version = "1.0.0"

[[package]]
name = "tauri-runtime"
version = "2.0.0"
"#;
    assert_eq!(
        forbidden_in_closure(lock),
        vec!["tauri-runtime".to_string()]
    );
    let clean = lock.replace(" \"tauri-runtime\",\n", "");
    assert!(forbidden_in_closure(&clean).is_empty());
}
