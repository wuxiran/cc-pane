//! 拆分护栏（docs/121 阶段 0）：搬移代码前后都必须通过、且快照不变。
//!
//! - P0.1 MCP 工具目录快照：`/mcp`（core）和 `/mcp-full`（full）两个面的
//!   name / description / input_schema（整个 `Tool` 序列化）对照 golden JSON；
//!   另有"各子路由工具数之和 == 合并后工具数"，防 `+` 合并时同名静默覆盖。
//!   重新生成：`UPDATE_GOLDEN=1 cargo test -p cc-panes --lib refactor_guard_tests`。
//! - P0.3 REST 路径清单：cli-hook / ctl / web / skills 依赖的路径必须仍在路由里。
//! - 源码扫描辅助 [`orchestrator_production_source`]：拼接主文件和
//!   `orchestrator_service/` 下所有文件的生产代码段，函数搬到哪个文件都能找到。
use super::*;
use std::path::Path;

const GOLDEN_RELATIVE_PATH: &str =
    "src/services/orchestrator_service/testdata/mcp_tool_catalog.golden.json";

/// 本文件不参与源码扫描：下面的路径清单本身就是字符串字面量。
const SELF_FILE_NAME: &str = "refactor_guard_tests.rs";

fn manifest_dir() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

fn collect_rs_files(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
    let mut entries: Vec<_> = std::fs::read_dir(dir)
        .unwrap_or_else(|error| panic!("read_dir {}: {error}", dir.display()))
        .map(|entry| entry.expect("dir entry").path())
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            collect_rs_files(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "rs")
            && path.file_name().is_some_and(|name| name != SELF_FILE_NAME)
        {
            out.push(path);
        }
    }
}

/// orchestrator 的全部源文件：主文件 + `orchestrator_service/` 子树（不含本文件）。
fn orchestrator_source_files() -> Vec<std::path::PathBuf> {
    let services = manifest_dir().join("src/services");
    let mut files = vec![services.join("orchestrator_service.rs")];
    collect_rs_files(&services.join("orchestrator_service"), &mut files);
    files
}

/// 每个文件只取 `#[cfg(test)]\nmod tests` 之前的生产代码，再按文件顺序拼接。
pub(super) fn orchestrator_production_source() -> String {
    let mut combined = String::new();
    for path in orchestrator_source_files() {
        let source = std::fs::read_to_string(&path)
            .unwrap_or_else(|error| panic!("read {}: {error}", path.display()))
            .replace("\r\n", "\n");
        let production = source.split("#[cfg(test)]\nmod tests").next().unwrap();
        combined.push_str(production);
        combined.push('\n');
    }
    combined
}

// ============ P0.1 工具目录快照 ============

/// 按生产挂载表 [`MCP_SURFACE_MOUNTS`] 出快照：每个挂载点的工具集合就是
/// `McpToolHandler::for_surface` 实际使用的 [`McpToolHandler::router_for_surface`]。
fn catalog_json() -> String {
    let mut catalog = serde_json::Map::new();
    for (_path, surface) in MCP_SURFACE_MOUNTS {
        let key = match surface {
            McpSurface::Core => "core",
            McpSurface::Full => "full",
        };
        let tools = McpToolHandler::router_for_surface(surface).list_all();
        let previous = catalog.insert(key.to_string(), serde_json::json!(tools));
        assert!(previous.is_none(), "工具面 {key} 被挂载了两次");
    }
    let mut text = serde_json::to_string_pretty(&serde_json::Value::Object(catalog))
        .expect("serialize tool catalog");
    text.push('\n');
    text
}

/// `/mcp` 必须是 core 面、`/mcp-full` 必须是全量面：挂错会让会话看到管理台工具。
#[test]
fn mcp_surface_mounts_are_pinned() {
    assert_eq!(
        MCP_SURFACE_MOUNTS,
        [("/mcp", McpSurface::Core), ("/mcp-full", McpSurface::Full)]
    );
}

#[test]
fn mcp_tool_catalog_matches_golden() {
    let golden_path = manifest_dir().join(GOLDEN_RELATIVE_PATH);
    let actual = catalog_json();
    if std::env::var_os("UPDATE_GOLDEN").is_some() {
        std::fs::create_dir_all(golden_path.parent().unwrap()).expect("create testdata dir");
        std::fs::write(&golden_path, &actual).expect("write golden");
        return;
    }
    let expected = std::fs::read_to_string(&golden_path)
        .unwrap_or_else(|error| {
            panic!(
                "read {}: {error}（首次生成请加 UPDATE_GOLDEN=1）",
                golden_path.display()
            )
        })
        .replace("\r\n", "\n");
    if actual != expected {
        let first_diff = actual
            .lines()
            .zip(expected.lines())
            .position(|(a, e)| a != e)
            .unwrap_or_else(|| actual.lines().count().min(expected.lines().count()));
        panic!(
            "MCP 工具目录与 golden 不一致（第 {} 行起）。纯搬移不应改变工具名/描述/schema；\
             确属有意变更请用 UPDATE_GOLDEN=1 重新生成并在 PR 里说明。\n actual: {:?}\n golden: {:?}",
            first_diff + 1,
            actual.lines().nth(first_diff),
            expected.lines().nth(first_diff),
        );
    }
}

/// `ToolRouter` 的 `+` 合并遇到同名工具会静默覆盖；各子路由数量之和必须等于合并后数量。
/// 新增子路由时把它加进这里（漏加会因为"合并后更多"而失败）。
#[test]
fn sub_tool_routers_have_disjoint_names() {
    let parts: Vec<(&str, ToolRouter<McpToolHandler>)> = vec![
        ("base", McpToolHandler::base_tool_router()),
        ("workflow", McpToolHandler::workflow_tool_router()),
        ("ai_panel", McpToolHandler::ai_panel_tool_router()),
        ("browser", McpToolHandler::browser_tool_router()),
        ("runner", McpToolHandler::runner_tool_router()),
        ("cursor_bridge", McpToolHandler::cursor_bridge_tool_router()),
    ];
    let merged = McpToolHandler::tool_router().list_all().len();
    let mut seen: HashMap<String, &str> = HashMap::new();
    let mut duplicates = Vec::new();
    let mut sum = 0;
    for (label, router) in &parts {
        let tools = router.list_all();
        sum += tools.len();
        for tool in tools {
            if let Some(previous) = seen.insert(tool.name.to_string(), label) {
                duplicates.push(format!("{} ({previous} / {label})", tool.name));
            }
        }
    }
    assert!(duplicates.is_empty(), "子路由间工具重名: {duplicates:?}");
    assert_eq!(
        sum, merged,
        "子路由工具数之和 {sum} != 合并后 {merged}：tool_router() 里有路由没列进本测试"
    );
}

// ============ P0.3 REST 路径清单 ============

/// 外部依赖的编排 REST 路径（契约）。消费方：
/// - cli-hook：hook-event、notifications/trigger、task-queue/permission-request(+/wait)、
///   terminal/session-started、terminal/session-identity-cleared、memory/recall、plan/tag、plan/recent
/// - ctl：launch-task、sessions
/// - opencode 插件 / codex 适配器：hook-event、terminal/session-started
/// - launch-task skill（REST fallback）：launch-task、task-status、session-status、
///   write-to-session、submit-to-session、kill-session、projects
/// - 其余为桌面自用但同样对外暴露的路径
const EXPECTED_REST_ROUTES: &[&str] = &[
    "/api/launch-task",
    "/api/retry-dispatched-task",
    "/api/projects",
    "/api/task-status/{task_id}",
    "/api/sessions",
    "/api/session-status/{session_id}",
    "/api/write-to-session",
    "/api/submit-to-session",
    "/api/kill-session",
    "/api/terminal/session-started",
    "/api/terminal/session-identity-cleared",
    "/api/notifications/trigger",
    "/api/ccchan/say",
    "/api/hook-event",
    "/api/task-queue/permission-request",
    "/api/task-queue/permission-request/wait",
    "/api/memory/recall",
    "/api/plan/tag",
    "/api/plan/recent",
    "/api/plan/search",
    "/api/plan/archive",
    "/api/health",
];

/// 挂在编排端口上的子路由前缀（`nest_service`）。`/mcp`、`/mcp-full` 由
/// [`MCP_SURFACE_MOUNTS`] 循环挂载，见 `mcp_surface_mounts_are_pinned` 与下方 build_router 检查。
const EXPECTED_NESTED_PREFIXES: &[&str] = &[
    "/api/heavy-jobs",
    "/acp",
    "/mesh",
    "/automations",
    "/provider-export",
];

/// 取每个 `.route(` / `.nest_service(` 的第一个参数：字符串字面量直接用，
/// 常量名（如 `dispatch_retry::RETRY_PATH`）到源码里找 `const NAME: &str = "...";` 解析。
fn routed_paths(source: &str, method: &str) -> Vec<String> {
    let needle = format!(".{method}(");
    let mut paths = Vec::new();
    for chunk in source.split(&needle).skip(1) {
        let arg = chunk.trim_start();
        let end = arg.find(',').unwrap_or(arg.len());
        let token = arg[..end].trim();
        if let Some(literal) = token.strip_prefix('"') {
            paths.push(literal.trim_end_matches('"').to_string());
        } else {
            let name = token.rsplit("::").next().unwrap_or(token);
            let decl = format!("const {name}: &str = \"");
            if let Some(start) = source.find(&decl) {
                let rest = &source[start + decl.len()..];
                paths.push(rest[..rest.find('"').unwrap()].to_string());
            } else {
                paths.push(token.to_string());
            }
        }
    }
    paths
}

#[test]
fn rest_route_inventory_is_still_served() {
    let source = orchestrator_production_source();
    let routes = routed_paths(&source, "route");
    let missing: Vec<&str> = EXPECTED_REST_ROUTES
        .iter()
        .copied()
        .filter(|path| !routes.iter().any(|route| route == path))
        .collect();
    assert!(
        missing.is_empty(),
        "编排 REST 路由缺失（外部客户端依赖）: {missing:?}；当前: {routes:?}"
    );

    let nested = routed_paths(&source, "nest_service");
    let missing: Vec<&str> = EXPECTED_NESTED_PREFIXES
        .iter()
        .copied()
        .filter(|path| !nested.iter().any(|route| route == path))
        .collect();
    assert!(
        missing.is_empty(),
        "编排子路由前缀缺失: {missing:?}；当前: {nested:?}"
    );
    assert!(
        source.contains("for (path, service) in mcp_surface_services {\n        router = router.nest_service(path, service);"),
        "build_router 必须按 MCP_SURFACE_MOUNTS 挂载 /mcp 与 /mcp-full"
    );
    assert!(
        nested.iter().any(|route| route.ends_with("::HUB_PATH")),
        "共享 MCP 聚合入口（mcp_hub::HUB_PATH）必须仍挂在编排端口"
    );
}
