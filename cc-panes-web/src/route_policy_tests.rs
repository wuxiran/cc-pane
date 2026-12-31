//! 路由策略表的穷举测试（docs/123 S2b）：表与路由注册源码一一对应。

use std::collections::BTreeMap;

use axum::http::Method;

use super::*;

/// 路由注册所在的源码，以及挂载前缀。`routes/mod.rs` 只取 `build_router` 函数体。
const SOURCES: &[(&str, &str, &str)] = &[
    ("routes/mod.rs", include_str!("routes/mod.rs"), ""),
    (
        "routes/fork_review.rs",
        include_str!("routes/fork_review.rs"),
        "/api",
    ),
    (
        "routes/task_verification.rs",
        include_str!("routes/task_verification.rs"),
        "/api",
    ),
];

/// 所有路由模块的源码：用来确认路由**只**在 [`SOURCES`] 里注册。
const ALL_ROUTE_MODULES: &[(&str, &str)] = &[
    ("routes/acp.rs", include_str!("routes/acp.rs")),
    (
        "routes/acp_handoff.rs",
        include_str!("routes/acp_handoff.rs"),
    ),
    (
        "routes/agent_sessions.rs",
        include_str!("routes/agent_sessions.rs"),
    ),
    (
        "routes/attachments.rs",
        include_str!("routes/attachments.rs"),
    ),
    (
        "routes/automations.rs",
        include_str!("routes/automations.rs"),
    ),
    ("routes/device.rs", include_str!("routes/device.rs")),
    ("routes/git.rs", include_str!("routes/git.rs")),
    ("routes/history.rs", include_str!("routes/history.rs")),
    ("routes/journal.rs", include_str!("routes/journal.rs")),
    (
        "routes/launch_profiles.rs",
        include_str!("routes/launch_profiles.rs"),
    ),
    (
        "routes/local_history.rs",
        include_str!("routes/local_history.rs"),
    ),
    ("routes/mcp.rs", include_str!("routes/mcp.rs")),
    ("routes/memory.rs", include_str!("routes/memory.rs")),
    ("routes/mesh.rs", include_str!("routes/mesh.rs")),
    ("routes/plans.rs", include_str!("routes/plans.rs")),
    ("routes/process.rs", include_str!("routes/process.rs")),
    (
        "routes/provider_export.rs",
        include_str!("routes/provider_export.rs"),
    ),
    ("routes/push.rs", include_str!("routes/push.rs")),
    (
        "routes/quick_commands.rs",
        include_str!("routes/quick_commands.rs"),
    ),
    ("routes/resources.rs", include_str!("routes/resources.rs")),
    ("routes/runner.rs", include_str!("routes/runner.rs")),
    (
        "routes/skill_library.rs",
        include_str!("routes/skill_library.rs"),
    ),
    ("routes/skills.rs", include_str!("routes/skills.rs")),
    (
        "routes/ssh_machines.rs",
        include_str!("routes/ssh_machines.rs"),
    ),
    (
        "routes/static_files.rs",
        include_str!("routes/static_files.rs"),
    ),
    ("routes/system.rs", include_str!("routes/system.rs")),
    (
        "routes/tab_schedules.rs",
        include_str!("routes/tab_schedules.rs"),
    ),
    ("routes/terminal.rs", include_str!("routes/terminal.rs")),
    ("routes/transfers.rs", include_str!("routes/transfers.rs")),
    (
        "routes/usage_stats.rs",
        include_str!("routes/usage_stats.rs"),
    ),
    (
        "routes/web_sessions.rs",
        include_str!("routes/web_sessions.rs"),
    ),
    ("routes/workflow.rs", include_str!("routes/workflow.rs")),
    (
        "routes/workflow_approvals.rs",
        include_str!("routes/workflow_approvals.rs"),
    ),
    ("main.rs", include_str!("main.rs")),
    ("web_auth.rs", include_str!("web_auth.rs")),
    ("ws_handler.rs", include_str!("ws_handler.rs")),
];

/// 去掉内联的测试模块（`#[cfg(test)]` 后紧跟 `mod x {`）及其后的全部内容。
fn production_part(source: &str) -> &str {
    let mut from = 0;
    while let Some(offset) = source[from..].find("#[cfg(test)]") {
        let at = from + offset;
        let rest = source[at + "#[cfg(test)]".len()..].trim_start();
        let line = rest.lines().next().unwrap_or("");
        if line.starts_with("mod ") && line.trim_end().ends_with('{') {
            return &source[..at];
        }
        from = at + 1;
    }
    source
}

/// `routes/mod.rs` 里 `build_router` 的函数体。
fn build_router_body(source: &str) -> &str {
    let start = source
        .find("pub fn build_router(")
        .expect("build_router in routes/mod.rs");
    let end = source[start..]
        .find("\n#[cfg(test)]")
        .map_or(source.len(), |end| start + end);
    &source[start..end]
}

/// 从 `start`（左括号之后）找到配对的右括号，返回括号内的文本。
fn balanced(text: &str, start: usize) -> &str {
    let mut depth = 1usize;
    for (offset, ch) in text[start..].char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return &text[start..start + offset];
                }
            }
            _ => {}
        }
    }
    panic!("unbalanced .route( call");
}

/// 括号深度为 0 的文本（嵌套括号里的内容换成空）。
fn top_level(text: &str) -> String {
    let mut depth = 0usize;
    let mut out = String::new();
    for ch in text.chars() {
        match ch {
            '(' => {
                if depth == 0 {
                    out.push('(');
                }
                depth += 1;
            }
            ')' => {
                depth -= 1;
                if depth == 0 {
                    out.push(')');
                }
            }
            _ if depth == 0 => out.push(ch),
            _ => {}
        }
    }
    out
}

const METHOD_FNS: &[(&str, RouteMethod)] = &[
    ("get", RouteMethod::Get),
    ("post", RouteMethod::Post),
    ("put", RouteMethod::Put),
    ("patch", RouteMethod::Patch),
    ("delete", RouteMethod::Delete),
    ("any", RouteMethod::Any),
];

/// 一段 `.route(...)` 参数里（路径之后）注册的方法，例如 `get(a).post(b)` → GET、POST。
fn methods_in(handler: &str) -> Vec<RouteMethod> {
    let flat = top_level(handler);
    let bytes = flat.as_bytes();
    let mut found = Vec::new();
    for (index, _) in flat.char_indices() {
        let boundary = index == 0 || matches!(bytes[index - 1], b'.' | b' ' | b'\n' | b'\t');
        if !boundary {
            continue;
        }
        for (name, method) in METHOD_FNS {
            if flat[index..].starts_with(&format!("{name}(")) {
                found.push(*method);
            }
        }
    }
    found
}

/// 源码里注册的（方法, 路径）及出现次数。
fn registered_routes() -> BTreeMap<(&'static str, String), usize> {
    let mut routes = BTreeMap::new();
    for (file, source, prefix) in SOURCES {
        let source = if *file == "routes/mod.rs" {
            build_router_body(source)
        } else {
            production_part(source)
        };
        let mut from = 0;
        while let Some(offset) = source[from..].find(".route(") {
            let start = from + offset + ".route(".len();
            let args = balanced(source, start);
            let path_start = args.find('"').expect("route path literal") + 1;
            let path_len = args[path_start..].find('"').expect("closing quote");
            let path = format!("{prefix}{}", &args[path_start..path_start + path_len]);
            let methods = methods_in(&args[path_start + path_len + 1..]);
            assert!(!methods.is_empty(), "{file}: no method for {path}");
            for method in methods {
                *routes.entry((method.as_str(), path.clone())).or_insert(0) += 1;
            }
            from = start + args.len();
        }
    }
    routes
}

fn policy_routes() -> BTreeMap<(&'static str, String), usize> {
    let mut routes = BTreeMap::new();
    for entry in ROUTE_POLICY {
        *routes
            .entry((entry.method.as_str(), entry.path.to_string()))
            .or_insert(0) += 1;
    }
    routes
}

#[test]
fn every_registered_route_has_exactly_one_policy_entry() {
    let registered = registered_routes();
    let policy = policy_routes();
    let missing: Vec<_> = registered
        .keys()
        .filter(|key| !policy.contains_key(*key))
        .collect();
    let stale: Vec<_> = policy
        .keys()
        .filter(|key| !registered.contains_key(*key))
        .collect();
    let duplicated: Vec<_> = policy.iter().filter(|(_, count)| **count > 1).collect();
    assert!(
        missing.is_empty() && stale.is_empty() && duplicated.is_empty(),
        "route policy out of sync with the router.\n\
         missing from ROUTE_POLICY (classify them in route_policy.rs): {missing:?}\n\
         in ROUTE_POLICY but not registered: {stale:?}\n\
         duplicated entries: {duplicated:?}"
    );
    let registrations: usize = registered.values().sum();
    assert_eq!(
        registrations,
        ROUTE_POLICY.len(),
        "a (method, path) pair is registered twice"
    );
}

/// 路由只能在 [`SOURCES`] 里注册：别的模块出现 `.route(` / `.nest(` / `.route_service(`
/// 就说明有路由绕开了上面的穷举。
#[test]
fn routes_are_only_registered_in_the_scanned_sources() {
    for (file, source) in ALL_ROUTE_MODULES {
        let production = production_part(source);
        for needle in [".route(", ".nest(", ".route_service(", ".nest_service("] {
            assert!(
                !production.contains(needle),
                "{file} registers routes with {needle}; add it to SOURCES in route_policy_tests.rs"
            );
        }
    }
    let router = build_router_body(SOURCES[0].1);
    for needle in [".route_service(", ".nest_service("] {
        assert!(!router.contains(needle), "build_router uses {needle}");
    }
    let nests = router.matches(".nest(").count();
    assert_eq!(
        nests, 1,
        "only the /api nest of fork_review + task_verification"
    );
    assert!(router.contains("fork_review::router().merge(task_verification::router())"));
}

#[test]
fn scanner_reads_chained_methods_and_layers() {
    assert_eq!(
        methods_in(r#" get(automations::root).post(automations::root)"#),
        vec![RouteMethod::Get, RouteMethod::Post]
    );
    assert_eq!(
        methods_in(
            " post(acp_handoff::handoff)\n.layer(axum::extract::DefaultBodyLimit::max(acp::LIMIT))"
        ),
        vec![RouteMethod::Post]
    );
    assert_eq!(
        methods_in(" get(|State(state): State<AppState>| async move { x(get(1)) })"),
        vec![RouteMethod::Get]
    );
    assert_eq!(methods_in(" any(acp::proxy_rest)"), vec![RouteMethod::Any]);
}

#[test]
fn classification_is_exact_method_plus_path_and_denies_by_default() {
    let cases = [
        (Method::POST, Some("/api/todos/query"), RouteClass::Read),
        (
            Method::POST,
            Some("/api/task-bindings/query"),
            RouteClass::Read,
        ),
        (Method::POST, Some("/api/todos"), RouteClass::DbWrite),
        (
            Method::POST,
            Some("/api/todos/reorder"),
            RouteClass::DbWrite,
        ),
        (Method::GET, Some("/api/todos/{id}"), RouteClass::Read),
        (Method::HEAD, Some("/api/todos/{id}"), RouteClass::Read),
        (Method::PATCH, Some("/api/todos/{id}"), RouteClass::DbWrite),
        (
            Method::DELETE,
            Some("/api/specs/{spec_id}"),
            RouteClass::DbWrite,
        ),
        (Method::POST, Some("/api/sessions"), RouteClass::DbWrite),
        (Method::GET, Some("/api/sessions"), RouteClass::Read),
        (
            Method::POST,
            Some("/api/sessions/{id}/adopt"),
            RouteClass::DbWrite,
        ),
        (
            Method::POST,
            Some("/api/sessions/{id}/write"),
            RouteClass::WriteAllowed,
        ),
        (Method::PUT, Some("/api/skills"), RouteClass::WriteAllowed),
        (
            Method::POST,
            Some("/api/memories"),
            RouteClass::WriteAllowed,
        ),
        (
            Method::PUT,
            Some("/api/acp/{*rest}"),
            RouteClass::WriteAllowed,
        ),
        (
            Method::POST,
            Some("/api/automations"),
            RouteClass::WriteAllowed,
        ),
        // Codex S2b 复审 MUST-FIX 2：一次检查跑 300–600 s、只写证据文件，不能占写许可；
        // 两个重建缓存的 refresh 只读时拒绝、放行后不持许可。
        (
            Method::POST,
            Some("/api/task-bindings/{id}/verification/run"),
            RouteClass::WriteAllowed,
        ),
        (
            Method::POST,
            Some("/api/usage-stats/refresh"),
            RouteClass::DbCacheRebuild,
        ),
        (
            Method::POST,
            Some("/api/session-index/refresh"),
            RouteClass::DbCacheRebuild,
        ),
        // 没登记的路由、没有模板、不认识的方法：一律按 DbWrite。
        (
            Method::POST,
            Some("/api/new-feature/query"),
            RouteClass::DbWrite,
        ),
        (Method::GET, Some("/api/new-feature"), RouteClass::DbWrite),
        (Method::POST, None, RouteClass::DbWrite),
        (
            Method::OPTIONS,
            Some("/api/todos/{id}"),
            RouteClass::DbWrite,
        ),
        (Method::PUT, Some("/api/todos/query"), RouteClass::DbWrite),
    ];
    for (method, path, expected) in cases {
        assert_eq!(classify(&method, path), expected, "{method} {path:?}");
    }
}

/// 表里的分类有据可查：所有 GET 都是 Read；DbWrite 都不是 GET。
#[test]
fn gets_are_reads_and_db_writes_are_not_gets() {
    for entry in ROUTE_POLICY {
        if entry.method == RouteMethod::Get {
            assert_eq!(entry.class, RouteClass::Read, "{}", entry.path);
        }
    }
    let db_writes = ROUTE_POLICY
        .iter()
        .filter(|entry| entry.class == RouteClass::DbWrite)
        .count();
    assert!(
        db_writes >= 60,
        "suspiciously few DbWrite routes: {db_writes}"
    );
}

/// [`ALL_ROUTE_MODULES`] + [`SOURCES`] 覆盖 `src/routes/` 下每个非测试源文件。
#[test]
fn scanned_module_lists_cover_every_route_module() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/routes");
    for entry in std::fs::read_dir(&dir).expect("routes dir") {
        let name = entry
            .expect("entry")
            .file_name()
            .to_string_lossy()
            .to_string();
        if !name.ends_with(".rs") || name.ends_with("_tests.rs") {
            continue;
        }
        let path = format!("routes/{name}");
        assert!(
            SOURCES.iter().any(|(file, _, _)| *file == path)
                || ALL_ROUTE_MODULES.iter().any(|(file, _)| *file == path),
            "{path} is not scanned by route_policy_tests.rs"
        );
    }
}
