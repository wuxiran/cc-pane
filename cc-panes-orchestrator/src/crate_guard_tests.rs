//! crate 边界护栏（docs/123 Q8）：本 crate 的依赖闭包里不能有 tauri，生产源码里也不能
//! 出现桌面专属类型（见 [`production_source_is_free_of_desktop_dependencies`]）。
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
 "middle 0.1.0 (registry+https://github.com/rust-lang/crates.io-index)",
 "other",
]

[[package]]
name = "middle"
version = "0.1.0"
source = "registry+https://github.com/rust-lang/crates.io-index"
dependencies = [
 "tauri-runtime 2.0.0",
]

[[package]]
name = "other"
version = "1.0.0"

[[package]]
name = "tauri-runtime"
version = "2.0.0"
"#;
    // 唯一通往 tauri 的路径要经过两条带版本的依赖项（`name ver (source)` 与 `name ver`）：
    // 解析器若把版本号当成包名的一部分，就走不到 `tauri-runtime`，这里会失败。
    assert_eq!(
        forbidden_in_closure(lock),
        vec!["tauri-runtime".to_string()]
    );
    let graph = lock_graph(lock);
    assert!(dependency_closure(&graph, CRATE_NAME).contains("middle"));
    let clean = lock.replace(" \"tauri-runtime 2.0.0\",\n", "");
    assert_ne!(clean, lock, "fixture 替换没生效");
    assert!(forbidden_in_closure(&clean).is_empty());
}

// ============ 源码边界 ============

/// 本 crate 生产代码里不该出现的片段：Tauri 与桌面专属类型、系统线程（clippy.toml 禁用）。
/// 注释与 `#[cfg(test)]` 项不算（扫描器先剔除）。
const PRODUCTION_FORBIDDEN: &[&str] = &[
    "tauri",
    "AppHandle",
    "TerminalBackendState",
    "cc_panes_lib",
    "thread::spawn",
];

/// 按完整标识符匹配的禁用名：`tauri::Emitter`。按子串匹配会误伤 core 的
/// `cc_panes_core::events::EventEmitter`（宿主无关的事件 trait，S6 第三片随
/// `workflow_tools` 搬进来）；`Emitter` 本身无论怎么写（`use tauri::Emitter`、
/// `tauri::Emitter as _`、`impl Emitter`）都仍是一个独立标识符，照样被拦。
const PRODUCTION_FORBIDDEN_IDENTS: &[&str] = &["Emitter"];

/// `text` 里是否出现了完整标识符 `ident`（前后都不是标识符字符）。
fn contains_ident(text: &str, ident: &str) -> bool {
    let is_ident_char = |c: char| c.is_alphanumeric() || c == '_';
    text.match_indices(ident).any(|(at, _)| {
        let before = text[..at].chars().next_back();
        let after = text[at + ident.len()..].chars().next();
        !before.is_some_and(is_ident_char) && !after.is_some_and(is_ident_char)
    })
}

#[test]
fn forbidden_idents_match_whole_identifiers_only() {
    for hit in [
        "use tauri_x::Emitter;",
        "impl Emitter for X {}",
        "Emitter as _",
        "x:Emitter,",
    ] {
        assert!(contains_ident(hit, "Emitter"), "{hit}");
    }
    for miss in [
        "use cc_panes_core::events::EventEmitter;",
        "struct UiEventEmitter;",
        "EmitterLike",
        "my_Emitter",
    ] {
        assert!(!contains_ident(miss, "Emitter"), "{miss}");
    }
}

fn src_dir() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("src")
}

fn canonical(path: &Path) -> std::path::PathBuf {
    std::fs::canonicalize(path)
        .unwrap_or_else(|error| panic!("canonicalize {}: {error}", path.display()))
}

fn rust_files_recursive(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
    for entry in std::fs::read_dir(dir).expect("read src dir") {
        let path = entry.expect("dir entry").path();
        if path.is_dir() {
            rust_files_recursive(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            out.push(path);
        }
    }
}

/// 从 `lib.rs` 出发经模块声明收集文件（剔除注释与 `#[cfg(test)]` 项），生产代码不得出现
/// [`PRODUCTION_FORBIDDEN`]；`src/` 下每个 `.rs` 都必须被声明（生产或测试模块），
/// 没被声明的游离文件不会编译，也就逃过了本护栏，同样判失败。
/// 只在测试 / `guard-scan` feature 下编译的模块。扫描器按 `is_cfg_test` 只剔除
/// `cfg(test)` / `cfg(all(test, ..))`，`cfg(any(test, feature = ".."))` 会被当成生产代码，
/// 所以这里按文件显式排除。
const TEST_ONLY_FILES: &[&str] = &["guard_scan.rs"];

/// 本 crate 的生产代码视图：模块树扫描结果去掉 [`TEST_ONLY_FILES`]。
fn production_modules(root: &Path) -> Vec<crate::guard_scan::ScannedModule> {
    let test_only: Vec<_> = TEST_ONLY_FILES
        .iter()
        .map(|file| canonical(&src_dir().join(file)))
        .collect();
    crate::guard_scan::scan_module_tree(root)
        .into_iter()
        .filter(|module| !test_only.contains(&canonical(&module.path)))
        .collect()
}

#[test]
fn production_source_is_free_of_desktop_dependencies() {
    let root = src_dir().join("lib.rs");
    let production = production_modules(&root);
    let production_files: Vec<_> = production.iter().map(|m| canonical(&m.path)).collect();
    // 测试专用模块不在生产视图里，但确实被声明了（否则排除是空操作，也说明文件名过时了）。
    let declared_all: Vec<_> = crate::guard_scan::declared_files(&root)
        .iter()
        .map(|path| canonical(path))
        .collect();
    for file in TEST_ONLY_FILES {
        let file = canonical(&src_dir().join(file));
        assert!(
            !production_files.contains(&file),
            "{} 只在测试 / guard-scan 构建里编译，不该算生产代码",
            file.display()
        );
        assert!(
            declared_all.contains(&file),
            "{} 没被声明：TEST_ONLY_FILES 过时",
            file.display()
        );
    }
    // 自检：扫描确实走进了子模块（含 `mcp.rs` 声明的 `mcp/` 目录）。
    for expected in [
        "lib.rs",
        "mcp.rs",
        "mcp/params_session.rs",
        "launch_spec.rs",
        "service.rs",
        "service/transport/router.rs",
        "service/workflow_tools.rs",
        "service/host_surface.rs",
        "service/desktop_owned/bot_tools.rs",
        "service/desktop_owned/mesh_tools.rs",
        "service/desktop_owned/browser_tools.rs",
    ] {
        assert!(
            production_files.contains(&canonical(&src_dir().join(expected))),
            "{expected} 未作为生产代码被扫描: {production_files:?}"
        );
    }
    assert!(
        !production_files.contains(&canonical(&src_dir().join("crate_guard_tests.rs"))),
        "crate_guard_tests.rs 只在测试构建里编译，不该算生产代码"
    );
    for module in &production {
        for needle in PRODUCTION_FORBIDDEN {
            assert!(
                !module.production.contains(needle),
                "{} 的生产代码出现了 `{needle}`：桌面依赖留在 src-tauri（docs/123 Q8）",
                module.path.display()
            );
        }
        for ident in PRODUCTION_FORBIDDEN_IDENTS {
            assert!(
                !contains_ident(&module.production, ident),
                "{} 的生产代码出现了 `{ident}`：桌面依赖留在 src-tauri（docs/123 Q8）",
                module.path.display()
            );
        }
    }

    let declared: Vec<_> = crate::guard_scan::declared_files(&root)
        .iter()
        .map(|path| canonical(path))
        .collect();
    let mut on_disk = Vec::new();
    rust_files_recursive(&src_dir(), &mut on_disk);
    for file in on_disk {
        let file = canonical(&file);
        assert!(
            declared.contains(&file),
            "{} 没被任何 mod 声明（游离文件不会编译，也逃过了本护栏）；删掉或声明它",
            file.display()
        );
    }
}
