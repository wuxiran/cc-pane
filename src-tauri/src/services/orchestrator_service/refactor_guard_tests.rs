//! 拆分护栏（docs/121 阶段 0）：搬移代码前后都必须通过、且快照不变。
//!
//! - P0.1 MCP 工具目录快照：按生产挂载表 `MCP_SURFACE_MOUNTS` 与
//!   `McpToolHandler::router_for_surface`（与生产同一推导）出 `/mcp`（core）和
//!   `/mcp-full`（full）两个面的 name / description / input_schema（整个 `Tool`
//!   序列化），对照 golden JSON。另有两道防"同名静默覆盖"：各子路由工具数之和 ==
//!   合并后工具数（`+` 合并）；每个 `#[tool_router]` 块声明的工具名唯一且数量 ==
//!   该子路由运行时工具数（块内同名）。
//!   重新生成：`UPDATE_GOLDEN=1 cargo test -p cc-panes --lib refactor_guard_tests`。
//! - P0.3 REST 路径+方法清单（源码级）：从 AST 取 `build_router` 等处的
//!   `.route(path, method(handler))`，常量按全限定模块路径解析，必须与清单完全一致。
//!   它只证明"源码里这样挂了"，不发请求；真正的 Router 请求测试在阶段 2
//!   （AppState::for_test 落地后、步骤 1.10 之前）补上。
//! - 源码扫描辅助 [`orchestrator_production_source`]：只收集从 orchestrator_service.rs
//!   经模块声明可达的文件，剔除注释与所有 `#[cfg(test)]` 项后拼接，函数搬到哪个文件都能找到。
//!   扫描器见 `cc_panes_orchestrator::guard_scan`（自带单元测试）。
use super::*;
use std::path::Path;

use cc_panes_orchestrator::guard_scan as scan;

/// docs/123 S8b-0 起 golden 随全部工具声明在 `cc-panes-orchestrator`（crate 自己的
/// `catalog_golden_tests` 读同一个文件）；这里按桌面的路径再比一次。
const GOLDEN_RELATIVE_PATH: &str = "../cc-panes-orchestrator/testdata/mcp_tool_catalog.golden.json";

/// 扫描树的根模块在 crate 里的路径（解析 `crate::services::orchestrator_service::X` 用）。
const ROOT_MODULE_IN_CRATE: &[&str] = &["services", "orchestrator_service"];

fn manifest_dir() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

/// orchestrator 模块树里所有可达源文件的生产代码视图。
fn orchestrator_modules() -> Vec<scan::ScannedModule> {
    scan::scan_module_tree(&manifest_dir().join("src/services/orchestrator_service.rs"))
}

/// docs/123 S6：宿主无关的编排代码搬进 `cc-panes-orchestrator`。护栏同时看两棵树，
/// 代码搬过去以后单一归属、工具声明、REST 清单与源码扫描都还看得见它。
const ORCHESTRATOR_CRATE_ROOT_FILE: &str = "../cc-panes-orchestrator/src/lib.rs";

/// 新 crate 里 `crate::X` 相对的就是 crate 根。
const ORCHESTRATOR_CRATE_ROOT_MODULE: &[&str] = &[];

/// 新 crate 里只在测试 / `guard-scan` feature 下编译的文件。`cfg(any(test, feature = ..))`
/// 不被 `is_cfg_test` 剔除，按文件显式排除（与新 crate 的 `crate_guard_tests` 同口径）。
const ORCHESTRATOR_CRATE_TEST_ONLY_FILES: &[&str] = &["guard_scan.rs"];

fn is_orchestrator_crate_test_only(path: &std::path::Path) -> bool {
    let crate_src = manifest_dir().join("../cc-panes-orchestrator/src");
    ORCHESTRATOR_CRATE_TEST_ONLY_FILES.iter().any(|file| {
        std::fs::canonicalize(crate_src.join(file)).ok() == std::fs::canonicalize(path).ok()
    })
}

/// `cc-panes-orchestrator` 模块树（从 `lib.rs` 出发）的生产代码视图（不含测试专用文件）。
fn orchestrator_crate_modules() -> Vec<scan::ScannedModule> {
    scan::scan_module_tree(&manifest_dir().join(ORCHESTRATOR_CRATE_ROOT_FILE))
        .into_iter()
        .filter(|module| !is_orchestrator_crate_test_only(&module.path))
        .collect()
}

/// 两棵树合起来：src-tauri 的 orchestrator_service 在前，新 crate 在后。
fn all_orchestrator_modules() -> Vec<scan::ScannedModule> {
    let mut modules = orchestrator_modules();
    modules.extend(orchestrator_crate_modules());
    modules
}

/// 可达文件的生产代码（无注释、无 `#[cfg(test)]` 项），按声明顺序拼接；含新 crate。
pub(super) fn orchestrator_production_source() -> String {
    let mut combined = String::new();
    for module in all_orchestrator_modules() {
        combined.push_str(&module.production);
        combined.push('\n');
    }
    combined
}

#[test]
fn scanned_tree_covers_declared_modules_only() {
    let modules = orchestrator_modules();
    let files: Vec<String> = modules
        .iter()
        .map(|module| {
            module
                .path
                .strip_prefix(manifest_dir())
                .unwrap_or(&module.path)
                .display()
                .to_string()
                .replace('\\', "/")
        })
        .collect();
    assert_eq!(files[0], "src/services/orchestrator_service.rs");
    for expected in [
        "src/services/orchestrator_service/lifecycle.rs",
        "src/services/orchestrator_service/ui/browser_tools.rs",
        "src/services/orchestrator_service/hooks/transition_listeners.rs",
    ] {
        assert!(
            files.iter().any(|f| f == expected),
            "{expected} 未被扫描: {files:?}"
        );
    }
    // #[cfg(test)] 声明的模块（本护栏自身）不算生产代码。
    assert!(
        !files.iter().any(|f| f.contains("refactor_guard")),
        "{files:?}"
    );
    // 新 crate 的树也被扫到（S6 搬过去的参数、DTO 与转换），且生产视图里看得见。
    let crate_files: Vec<String> = orchestrator_crate_modules()
        .iter()
        .map(|module| module.path.display().to_string().replace('\\', "/"))
        .collect();
    for expected in [
        "cc-panes-orchestrator/src/lib.rs",
        "cc-panes-orchestrator/src/mcp/params_session.rs",
        "cc-panes-orchestrator/src/mcp/params_dispatch.rs",
        "cc-panes-orchestrator/src/mcp/params_collaboration.rs",
        "cc-panes-orchestrator/src/launch_spec.rs",
        "cc-panes-orchestrator/src/transport/rest_launch.rs",
        "cc-panes-orchestrator/src/auth.rs",
        // S6 第三片：McpToolHandler、工具、REST handler 与 build_router。
        "cc-panes-orchestrator/src/service/ui/ai_panel.rs",
        "cc-panes-orchestrator/src/service/admin/runner_tools.rs",
        "cc-panes-orchestrator/src/service/admin/cursor_bridge_tools.rs",
        "cc-panes-orchestrator/src/service/transport/router.rs",
        "cc-panes-orchestrator/src/service/transport/auth.rs",
        "cc-panes-orchestrator/src/service/transport/rest_launch.rs",
        "cc-panes-orchestrator/src/service/transport/rest_sessions.rs",
        "cc-panes-orchestrator/src/service/transport/rest_hooks.rs",
        "cc-panes-orchestrator/src/service/transport/rest_memory.rs",
        "cc-panes-orchestrator/src/service/transport/rest_plan.rs",
        "cc-panes-orchestrator/src/service/collaboration/binding_tools.rs",
        "cc-panes-orchestrator/src/service/collaboration/plan_tools.rs",
        "cc-panes-orchestrator/src/service/dispatch/dispatch.rs",
        "cc-panes-orchestrator/src/service/session/launch.rs",
        "cc-panes-orchestrator/src/service/session/launch_prompt.rs",
        "cc-panes-orchestrator/src/service/session/launch_ports.rs",
        "cc-panes-orchestrator/src/service/context.rs",
        "cc-panes-orchestrator/src/service/session/launch_service.rs",
        "cc-panes-orchestrator/src/service/session/launch_spec.rs",
        "cc-panes-orchestrator/src/service/workflow_tools.rs",
        // S8b-0：端口与 17 个桌面工具的声明。
        "cc-panes-orchestrator/src/service/host_surface.rs",
        "cc-panes-orchestrator/src/service/desktop_owned/bot_tools.rs",
        "cc-panes-orchestrator/src/service/desktop_owned/mesh_tools.rs",
        "cc-panes-orchestrator/src/service/desktop_owned/browser_tools.rs",
    ] {
        assert!(
            crate_files.iter().any(|f| f.ends_with(expected)),
            "{expected} 未被扫描: {crate_files:?}"
        );
    }
    // 扫描器本身（`cfg(any(test, feature = "guard-scan"))`）不在生产视图里，
    // 但它确实在新 crate 的模块树上（否则排除是空操作）。
    assert!(
        !crate_files
            .iter()
            .any(|f| f.ends_with("cc-panes-orchestrator/src/guard_scan.rs")),
        "guard_scan.rs 不该算生产代码: {crate_files:?}"
    );
    assert!(
        scan::scan_module_tree(&manifest_dir().join(ORCHESTRATOR_CRATE_ROOT_FILE))
            .iter()
            .any(|module| is_orchestrator_crate_test_only(&module.path)),
        "ORCHESTRATOR_CRATE_TEST_ONLY_FILES 过时：模块树里找不到 guard_scan.rs"
    );
    let production = orchestrator_production_source();
    assert!(
        production.contains("pub struct McpLaunchTaskParams")
            && production.contains("fn from_rest(req: LaunchTaskRequest) -> Self"),
        "源码扫描必须覆盖 cc-panes-orchestrator"
    );
    assert!(
        !production.contains("fn browser_instruction_line_switches_on_setting_and_ego")
            && !production.contains("mod browser_instruction_tests"),
        "非 `tests` 命名的 #[cfg(test)] 模块也必须剔除"
    );
}

/// 生产代码里定义的函数（含 impl / trait 方法）与类型的标识符，按 AST 收集，
/// 不受泛型参数、`pub(..)`、`async`、换行排版影响。
fn defined_identifiers(modules: &[scan::ScannedModule]) -> std::collections::BTreeSet<String> {
    use syn::visit::Visit;

    #[derive(Default)]
    struct Collector(std::collections::BTreeSet<String>);
    impl<'ast> Visit<'ast> for Collector {
        fn visit_item_fn(&mut self, item: &'ast syn::ItemFn) {
            self.0.insert(item.sig.ident.to_string());
            syn::visit::visit_item_fn(self, item);
        }
        fn visit_impl_item_fn(&mut self, item: &'ast syn::ImplItemFn) {
            self.0.insert(item.sig.ident.to_string());
            syn::visit::visit_impl_item_fn(self, item);
        }
        fn visit_trait_item_fn(&mut self, item: &'ast syn::TraitItemFn) {
            self.0.insert(item.sig.ident.to_string());
            syn::visit::visit_trait_item_fn(self, item);
        }
        fn visit_item_struct(&mut self, item: &'ast syn::ItemStruct) {
            self.0.insert(item.ident.to_string());
            syn::visit::visit_item_struct(self, item);
        }
        fn visit_item_enum(&mut self, item: &'ast syn::ItemEnum) {
            self.0.insert(item.ident.to_string());
            syn::visit::visit_item_enum(self, item);
        }
        fn visit_item_type(&mut self, item: &'ast syn::ItemType) {
            self.0.insert(item.ident.to_string());
            syn::visit::visit_item_type(self, item);
        }
        fn visit_item_union(&mut self, item: &'ast syn::ItemUnion) {
            self.0.insert(item.ident.to_string());
            syn::visit::visit_item_union(self, item);
        }
    }

    let mut collector = Collector::default();
    for module in modules {
        collector.visit_file(&module.ast);
    }
    collector.0
}

/// docs/121 3.2：report / directive 队列纯逻辑、wait 观测、回执缓存与 pipe 工作空间 id
/// 只在 `cc_panes_core::orchestration` 里有一份。桌面端再定义一份同名函数 / 类型，
/// 两边规则就会悄悄分叉。按 AST 标识符比对（泛型函数、impl 方法都算）；
/// 测试辅助（`#[cfg(test)]`）不算生产代码，不受此限。
#[test]
fn moved_queue_and_wait_logic_has_a_single_home_in_core() {
    let modules = all_orchestrator_modules();
    let defined = defined_identifiers(&modules);
    // 自检：标识符收集确实看到了泛型函数与 impl 方法。
    for known in ["backend_call_for_state", "from_app_state", "CollabCtx"] {
        assert!(defined.contains(known), "标识符收集漏掉了 `{known}`");
    }
    for name in [
        "enqueue_pending_report_at_attempt",
        "enqueue_pending_report_with_queued_at",
        "take_pending_reports",
        "clear_pending_reports",
        "dropped_pending_report",
        "pending_report_expired",
        "report_correlation_id",
        "report_delivery_key",
        "is_delivery_failure_reason",
        "pending_flush_action",
        "pending_level_action",
        "PendingWorkerReport",
        "PendingReportMap",
        "DroppedPendingReport",
        "PendingEnqueueResult",
        "PendingReportBatch",
        "PendingFlushAction",
        "BoundedReportCache",
        "ReportDeliveryKey",
        "SentReportCache",
        "FailedReportCache",
        "enqueue_pending_directive",
        "take_pending_directives",
        "clear_pending_directives",
        "prune_expired_pending_directives",
        "pending_directive_expired",
        "resolve_directive_targets",
        "PendingDirective",
        "PendingDirectiveMap",
        "PendingDirectiveBatch",
        "DirectiveEnqueueResult",
        "DiscardedDirective",
        "DirectiveTarget",
        "DirectiveKind",
        "TabMessageRoute",
        "observe_wait_status",
        "wait_for_session_with_query",
        "normalized_wait_timeout_ms",
        "WaitObservation",
        "WaitForSessionResult",
        "pipe_workspace_id",
    ] {
        assert!(
            !defined.contains(name),
            "`{name}` 又在 orchestrator_service 里定义了一份；它属于 cc_panes_core::orchestration"
        );
    }
    let production = orchestrator_production_source();
    for module in [
        "cc_panes_core::orchestration::report_queue",
        "cc_panes_core::orchestration::report_delivery_cache",
        "cc_panes_core::orchestration::directive_queue",
        "cc_panes_core::orchestration::wait",
        "cc_panes_core::orchestration::pipe",
    ] {
        assert!(
            production.contains(module),
            "orchestrator_service 应经 `{module}` 使用搬进 core 的逻辑"
        );
    }
}

/// `cc_panes_core::orchestration` 的生产代码里不该出现的片段：投递与运行时（tauri、
/// 自起线程 / 任务、终端后端、事件服务）属于桌面端或将来 daemon 的端口实现。
const CORE_ORCHESTRATION_FORBIDDEN: &[&str] = &[
    "tauri::",
    "AppHandle",
    "thread::spawn",
    "tokio::spawn",
    "spawn_blocking",
    "TerminalBackend",
    "PipeEventService",
    "Emitter",
];

fn core_orchestration_dir() -> std::path::PathBuf {
    manifest_dir().join("../cc-panes-core/src/orchestration")
}

/// 目录下全部 `.rs`（递归子目录）。
fn rust_files_recursive(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap_or_else(|e| panic!("read {}: {e}", dir.display())) {
        let path = entry.expect("dir entry").path();
        if path.is_dir() {
            rust_files_recursive(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            out.push(path);
        }
    }
}

fn canonical(path: &Path) -> std::path::PathBuf {
    path.canonicalize()
        .unwrap_or_else(|e| panic!("canonicalize {}: {e}", path.display()))
}

/// docs/121 3.2 边界护栏（原在 core `orchestration/boundary_tests.rs`，审阅后改用本文件的
/// `syn` 扫描器）：从 `orchestration/mod.rs` 出发经模块声明递归收集文件，按 AST 剔除
/// 所有 `#[cfg(test)]` 项（任意位置、任意名字）与注释，剩下的生产代码不得出现
/// [`CORE_ORCHESTRATION_FORBIDDEN`]。目录里（含子目录）每个 `.rs` 都必须被声明——
/// 生产模块或 `#[cfg(test)]` 模块——没被声明的游离文件同样判失败。
#[test]
fn core_orchestration_production_is_free_of_desktop_and_runtime_dependencies() {
    let dir = core_orchestration_dir();
    let root = dir.join("mod.rs");
    let production = scan::scan_module_tree(&root);
    let production_files: Vec<_> = production.iter().map(|m| canonical(&m.path)).collect();
    for expected in [
        "directive_queue.rs",
        "mod.rs",
        "pipe.rs",
        "report_delivery_cache.rs",
        "report_queue.rs",
        "wait.rs",
    ] {
        assert!(
            production_files.contains(&canonical(&dir.join(expected))),
            "{expected} 未作为生产代码被扫描: {production_files:?}"
        );
    }
    for test_only in ["test_support.rs", "boundary_tests.rs"] {
        assert!(
            !production_files.contains(&canonical(&dir.join(test_only))),
            "{test_only} 只在测试构建里编译，不该算生产代码"
        );
    }
    for module in &production {
        for needle in CORE_ORCHESTRATION_FORBIDDEN {
            assert!(
                !module.production.contains(needle),
                "{} 的生产代码出现了 `{needle}`：投递 / 运行时依赖不属于 core::orchestration",
                module.path.display()
            );
        }
    }

    let declared: Vec<_> = scan::declared_files(&root)
        .iter()
        .map(|path| canonical(path))
        .collect();
    let mut on_disk = Vec::new();
    rust_files_recursive(&dir, &mut on_disk);
    for file in on_disk {
        let file = canonical(&file);
        assert!(
            declared.contains(&file),
            "{} 没被任何 mod 声明（游离文件不会编译，也逃过了本护栏）；删掉或声明它",
            file.display()
        );
    }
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

fn sub_tool_routers() -> Vec<(&'static str, ToolRouter<McpToolHandler>)> {
    vec![
        (
            "dispatch_tool_router",
            McpToolHandler::dispatch_tool_router(),
        ),
        ("launch_tool_router", McpToolHandler::launch_tool_router()),
        (
            "workflow_tool_router",
            McpToolHandler::workflow_tool_router(),
        ),
        (
            "ai_panel_tool_router",
            McpToolHandler::ai_panel_tool_router(),
        ),
        ("browser_tool_router", McpToolHandler::browser_tool_router()),
        ("runner_tool_router", McpToolHandler::runner_tool_router()),
        (
            "cursor_bridge_tool_router",
            McpToolHandler::cursor_bridge_tool_router(),
        ),
        (
            "launch_profile_tool_router",
            McpToolHandler::launch_profile_tool_router(),
        ),
        (
            "mcp_config_tool_router",
            McpToolHandler::mcp_config_tool_router(),
        ),
        (
            "workspace_tool_router",
            McpToolHandler::workspace_tool_router(),
        ),
        (
            "memory_todo_skill_tool_router",
            McpToolHandler::memory_todo_skill_tool_router(),
        ),
        (
            "task_status_tool_router",
            McpToolHandler::task_status_tool_router(),
        ),
        (
            "open_terminal_tab_tool_router",
            McpToolHandler::open_terminal_tab_tool_router(),
        ),
        (
            "create_worktree_tool_router",
            McpToolHandler::create_worktree_tool_router(),
        ),
        (
            "ssh_machine_tool_router",
            McpToolHandler::ssh_machine_tool_router(),
        ),
        ("mesh_tool_router", McpToolHandler::mesh_tool_router()),
        ("bot_tool_router", McpToolHandler::bot_tool_router()),
        ("github_tool_router", McpToolHandler::github_tool_router()),
        (
            "ui_files_tool_router",
            McpToolHandler::ui_files_tool_router(),
        ),
        ("canvas_tool_router", McpToolHandler::canvas_tool_router()),
        ("history_tool_router", McpToolHandler::history_tool_router()),
        (
            "session_io_tool_router",
            McpToolHandler::session_io_tool_router(),
        ),
        ("binding_tool_router", McpToolHandler::binding_tool_router()),
        ("plan_tool_router", McpToolHandler::plan_tool_router()),
        (
            "workbench_tool_router",
            McpToolHandler::workbench_tool_router(),
        ),
        (
            "workbench_schedule_tool_router",
            McpToolHandler::workbench_schedule_tool_router(),
        ),
        (
            "tab_schedule_tool_router",
            McpToolHandler::tab_schedule_tool_router(),
        ),
    ]
}

/// `ToolRouter` 的 `+` 合并遇到同名工具会静默覆盖；各子路由数量之和必须等于合并后数量。
/// 新增子路由时把它加进 [`sub_tool_routers`]（漏加会因为"合并后更多"而失败）。
#[test]
fn sub_tool_routers_have_disjoint_names() {
    let parts = sub_tool_routers();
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

/// 同一个 `#[tool_router]` 块里两个 `#[tool]` 解析出同名（`#[tool(name = "..")]`）时，
/// 后者在路由构造时就把前者覆盖了，`list_all()` 看不出来。按声明比对：
/// 每块声明的工具名唯一，且声明数 == 该子路由运行时工具数。
#[test]
fn tool_declarations_are_unique_within_each_router() {
    let declared = scan::declared_tools(&all_orchestrator_modules());
    let runtime: Vec<(&str, usize)> = sub_tool_routers()
        .iter()
        .map(|(label, router)| (*label, router.list_all().len()))
        .collect();
    let declared_routers: Vec<&str> = declared.keys().map(String::as_str).collect();
    let mut runtime_routers: Vec<&str> = runtime.iter().map(|(label, _)| *label).collect();
    runtime_routers.sort_unstable();
    assert_eq!(
        declared_routers, runtime_routers,
        "源码里的 #[tool_router] 块与 sub_tool_routers() 不一致"
    );
    for (label, count) in runtime {
        let names = &declared[label];
        let mut unique = names.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(
            unique.len(),
            names.len(),
            "{label} 内有同名 #[tool] 声明: {names:?}"
        );
        assert_eq!(
            names.len(),
            count,
            "{label} 声明了 {} 个 #[tool]，运行时只有 {count} 个",
            names.len()
        );
    }
}

// ============ P0.3 REST 路径+方法清单（源码级） ============

/// 外部依赖的编排 REST 路由（契约）："方法 路径"。消费方：
/// - cli-hook：hook-event、notifications/trigger、task-queue/permission-request(+/wait)、
///   terminal/session-started、terminal/session-identity-cleared、memory/recall、plan/tag、plan/recent
/// - ctl：launch-task、sessions
/// - opencode 插件 / codex 适配器：hook-event、terminal/session-started
/// - launch-task skill（REST fallback）：launch-task、task-status、session-status、
///   write-to-session、submit-to-session、kill-session、projects
/// - 其余为桌面自用但同样对外暴露的路由
///
/// 与源码里的 `.route(..)` 集合必须完全一致：删、改路径、改方法、加新路由都要改这里。
const EXPECTED_REST_ROUTES: &[&str] = &[
    "POST /api/launch-task",
    "POST /api/retry-dispatched-task",
    "POST /api/internal/orchestration-write",
    "GET /api/workflow-approvals",
    "POST /api/workflow-approvals/approve",
    "GET /api/projects",
    "GET /api/task-status/{task_id}",
    "GET /api/sessions",
    "GET /api/session-status/{session_id}",
    "POST /api/write-to-session",
    "POST /api/submit-to-session",
    "POST /api/kill-session",
    "POST /api/terminal/session-started",
    "POST /api/terminal/session-identity-cleared",
    "POST /api/notifications/trigger",
    "POST /api/ccchan/say",
    "POST /api/hook-event",
    "POST /api/task-queue/permission-request",
    "POST /api/task-queue/permission-request/wait",
    "POST /api/memory/recall",
    "POST /api/plan/tag",
    "GET /api/plan/recent",
    "POST /api/plan/search",
    "POST /api/plan/archive",
    "GET /api/health",
];

// These two routers moved into the scanned crate in S14. Pin their
// complete paths separately from the existing top-level inventory.
const EXPECTED_CHILD_ROUTES: &[&str] = &[
    "GET /api/heavy-jobs/",
    "POST /api/heavy-jobs/acquire",
    "POST /api/heavy-jobs/release",
    "POST /api/heavy-jobs/heartbeat",
    "GET /mesh/bots",
    "PATCH /mesh/bots/{bot_id}",
    "POST /mesh/bots/{bot_id}/messages",
    "GET /mesh/bots/{bot_id}/messages/{prompt_id}",
    "GET /mesh/contacts",
    "POST /mesh/contacts/{device_id}/{bot_id}/messages",
    "GET /mesh/contacts/{device_id}/{bot_id}/messages/{prompt_id}",
    "POST /mesh/contacts/{device_id}/{bot_id}/permission",
];

/// 挂在编排端口上的子路由前缀（`nest_service`，字面量或本树常量）。`/mcp`、`/mcp-full` 由
/// [`MCP_SURFACE_MOUNTS`] 循环挂载，见 `mcp_surface_mounts_are_pinned` 与下方 build_router 检查；
/// 共享 MCP 聚合入口用 cc-panes-core 的常量，单独断言。
const EXPECTED_NESTED_PREFIXES: &[&str] = &[
    "/api/heavy-jobs",
    "/acp",
    "/mesh",
    "/automations",
    "/provider-export",
];

const HUB_PATH_EXPR: &str = "cc_panes_core::services::mcp_hub::HUB_PATH";

/// 把 `.route` / `.nest_service` 的路径参数解析成字符串：字面量直接用；本树常量按
/// 全限定模块路径查表；解析不了的（跨 crate 常量、`use` 别名、局部变量）保留原文并带
/// `<unresolved ..>`/`<external ..>` 前缀，必然不等于任何路径字面量。
fn resolve_route_path(
    call: &scan::RouteCall,
    consts: &std::collections::BTreeMap<String, String>,
    crate_root: &[&str],
) -> String {
    match &call.path {
        scan::PathArg::Literal(value) => value.clone(),
        scan::PathArg::Path(path) => {
            let text: Vec<String> = path.segments.iter().map(|s| s.ident.to_string()).collect();
            let text = text.join("::");
            match scan::qualify_path(&call.module_path, path, crate_root) {
                Ok(qualified) => consts
                    .get(&qualified.join("::"))
                    .cloned()
                    .unwrap_or_else(|| format!("<unresolved {text}>")),
                Err(_) => format!("<external {text}>"),
            }
        }
        scan::PathArg::Other(text) => format!("<expr {text}>"),
    }
}

/// 一棵模块树的 REST 清单；常量只在本树内解析（`crate::` 相对 `crate_root`）。
fn rest_inventory_of(
    source_modules: &[scan::ScannedModule],
    crate_root: &[&str],
) -> (Vec<String>, Vec<String>) {
    let consts = scan::string_consts(source_modules);
    let mut routes = Vec::new();
    let mut nested = Vec::new();
    for call in scan::route_calls(source_modules) {
        let path = resolve_route_path(&call, &consts, crate_root);
        if call.call == "route" {
            let prefix = match call.module_path.last().map(String::as_str) {
                Some("heavy_jobs") => "/api/heavy-jobs",
                Some("mesh_routes") => "/mesh",
                _ => "",
            };
            routes.push(format!("{} {prefix}{path}", call.methods.join(",")));
        } else {
            nested.push(path);
        }
    }
    routes.sort();
    nested.sort();
    (routes, nested)
}

/// src-tauri 的 orchestrator_service 与 `cc-panes-orchestrator` 两棵树合起来的 REST 清单：
/// 路由搬到新 crate 以后仍然算数，同一路由在两边各挂一次会出现两遍（清单里只有一遍）。
fn rest_inventory() -> (Vec<String>, Vec<String>) {
    let (mut routes, mut nested) = rest_inventory_of(&orchestrator_modules(), ROOT_MODULE_IN_CRATE);
    let (crate_routes, crate_nested) = rest_inventory_of(
        &orchestrator_crate_modules(),
        ORCHESTRATOR_CRATE_ROOT_MODULE,
    );
    routes.extend(crate_routes);
    nested.extend(crate_nested);
    routes.sort();
    nested.sort();
    (routes, nested)
}

#[test]
fn rest_path_and_method_inventory_matches_source() {
    let (routes, nested) = rest_inventory();
    let mut expected: Vec<String> = EXPECTED_REST_ROUTES
        .iter()
        .chain(EXPECTED_CHILD_ROUTES)
        .map(|s| s.to_string())
        .collect();
    expected.sort();
    assert_eq!(
        routes, expected,
        "编排 REST 路由（方法+路径）与清单不一致；外部客户端依赖这些路由，有意变更请同步清单"
    );

    let mut expected_nested: Vec<String> = EXPECTED_NESTED_PREFIXES
        .iter()
        .map(|s| s.to_string())
        .collect();
    // 跨 crate 常量不在本树常量表里，按原文出现；其值在下面运行时断言。
    expected_nested.push(format!("<unresolved {HUB_PATH_EXPR}>"));
    expected_nested.push("<unresolved path>".to_string());
    expected_nested.sort();
    assert_eq!(
        nested, expected_nested,
        "编排子路由前缀与清单不一致（`<unresolved path>` 是 MCP_SURFACE_MOUNTS 循环里的变量）"
    );
    // 共享 MCP 聚合入口：既要挂的是这个常量，也要常量值不变。
    assert_eq!(cc_panes_core::services::mcp_hub::HUB_PATH, "/mcp-hub");

    let production = orchestrator_production_source();
    assert!(
        production.contains(
            "for (path, service) in mcp_surface_services {\n        router = router.nest_service(path, service);"
        ),
        "build_router 必须按 MCP_SURFACE_MOUNTS 挂载 /mcp 与 /mcp-full"
    );
}

// ============ 3.1 workflow 驱动器归 core ============

/// 驱动器（docs/121 3.1）在 `cc-panes-core::services::workflow_driver`：桌面只装唤醒器、
/// 提供三个端口实现，不再自带驱动逻辑；core 侧不依赖 tauri、不开系统线程。
#[test]
fn workflow_driver_lives_in_core_without_tauri() {
    let production = orchestrator_production_source();
    for moved in [
        "fn run_driver(",
        "fn enqueue_active(",
        "fn advance_one(",
        "fn dispatch_job(",
        "fn notify_approval(",
        "fn finish_owned_parent(",
        "fn emit_changed(",
    ] {
        assert!(
            !production.contains(moved),
            "{moved} 应只在 cc-panes-core/src/services/workflow_driver.rs"
        );
    }
    let compact: String = production.split_whitespace().collect();
    assert!(
        compact
            .contains("tokio::spawn(run_driver(driver,rx,cancel,RecoveryMode::ExclusiveStartup,))"),
        "桌面必须经 core 的 run_driver 启动驱动器，并声明独占启动恢复"
    );

    let core = scan::scan_module_tree(
        &manifest_dir().join("../cc-panes-core/src/services/workflow_driver.rs"),
    );
    assert_eq!(core.len(), 1, "测试模块不算生产代码");
    let core = &core[0].production;
    for name in [
        "fn run_driver(",
        "fn advance_one(",
        "fn dispatch_job(",
        "fn notify_approval(",
        "fn finish_owned_parent(",
        "fn emit_changed(",
        "trait WorkflowDispatcher",
        "trait WorkflowNotifier",
    ] {
        assert!(core.contains(name), "core workflow_driver.rs 缺少 {name}");
    }
    assert!(!core.contains("tauri"), "core 驱动器不得依赖 tauri");
    assert!(
        !core.contains("thread::spawn"),
        "clippy.toml 禁止 std::thread::spawn"
    );
}

// ============ 3.3 启动管线归 core ============

/// docs/121 3.3：启动管线（参数解析、运行时 / prompt 解析、建会话的 deadline 与回收、
/// history / `tasks` 记账、端口与窄上下文）只在 `cc_panes_core::services::session_launch`
/// 里有一份。桌面端只留端口实现（`DesktopSessionBackend` / `DesktopLaunchEnvironment`）、
/// 传输层 DTO 转换与旧签名包装；再定义一份同名函数 / 类型，两边规则就会悄悄分叉。
/// `record_launching_task`、`is_project_registered` 这类桌面方法 / 包装不在名单里。
#[test]
fn launch_pipeline_has_a_single_home_in_core() {
    let modules = all_orchestrator_modules();
    let defined = defined_identifiers(&modules);
    for known in [
        "DesktopSessionBackend",
        "DesktopLaunchEnvironment",
        "desktop_launch_service",
    ] {
        assert!(defined.contains(known), "标识符收集漏掉了 `{known}`");
    }
    for name in [
        // 端口与窄上下文
        "LaunchCtx",
        "LaunchEnvironment",
        "LaunchSessionBackend",
        "LaunchHistoryBackfill",
        "LaunchHistoryBackfillRequest",
        "CreatedTerminalSession",
        "TerminalBackendKind",
        "blocking_backend_call",
        // 管线与输入输出
        "LaunchService",
        "LaunchSpec",
        "LaunchSurface",
        "LaunchError",
        "LaunchOutcome",
        "LaunchPlan",
        "CreatedLaunch",
        "validate_launch_spec",
        "parse_launch_choices",
        "log_session_created",
        "OrchestratorLaunchEvent",
        // 建会话
        "launch_session",
        "launch_session_with_backfill_start",
        "create_session_with_deadline",
        "spawn_codex_backfill_if_needed",
        "needs_codex_launch_history_backfill",
        "ResolvedLaunchProvider",
        // prompt / 运行时
        "LaunchPromptDelivery",
        "prepare_launch_prompt",
        "externalize_long_prompt",
        "write_prompt_file",
        "wait_for_paste_ready",
        "LaunchRuntimeKind",
        "ResolvedLaunchRuntime",
        "ProjectLaunchContext",
        "resolve_launch_runtime",
        "resolve_runtime_launch_cwd",
        "select_launch_runtime_kind",
        "runtime_notice",
        "validate_fork_runtime",
        "fork_runtime_conflict",
        "resolve_project_launch_context",
        "apply_project_launch_context_to_request",
        "find_workspace_for_launch",
        "parse_wsl_unc_path",
        "resolve_wsl_launch_info",
        "resolve_ssh_launch_info",
        // 记账与查找
        "replay_recorded_account",
        "apply_recorded_account",
        "RestLaunchRecord",
        "record_rest_launch",
        "merge_notice",
        "TaskStatus",
        "cleanup_stale_tasks",
        "cleanup_stale_tasks_at",
        "resolve_parent_session",
        "normalize_path",
        "registered_path_matches",
        "project_path_is_registered",
        // 参数解析与派发绑定
        "parse_launch_cli_tool",
        "parse_provider_selection",
        "trim_optional_string",
        "ensure_mcp_yolo_profile_allowed",
        "resolve_orchestrator_launch_profile",
        "dispatch_task_environment",
        "mark_dispatch_binding_started",
        "dispatch_running_status",
    ] {
        assert!(
            !defined.contains(name),
            "`{name}` 又在 orchestrator_service 里定义了一份；它属于 cc_panes_core::services::session_launch"
        );
    }
    let production = orchestrator_production_source();
    assert!(
        production.contains("cc_panes_core::services::session_launch"),
        "orchestrator_service 应经 cc_panes_core::services::session_launch 使用启动管线"
    );
    // 两个入口都经桌面组装进 core 的管线，而不是各自拼一份。
    let compact: String = production.split_whitespace().collect();
    assert!(
        compact.contains("desktop_launch_service(&state).launch(LaunchSpec::from_rest(req))"),
        "REST /api/launch-task 必须走 core 管线"
    );
    assert!(
        compact.contains(
            "desktop_launch_service(&self.state).launch(LaunchSpec::from_mcp(params,caller_launch_id))"
        ),
        "MCP launch_task 必须走 core 管线"
    );
}

/// core 启动管线的生产代码里不该出现的片段：Tauri、桌面组合根与桌面端口实现、系统线程。
/// （`tokio::spawn` / `spawn_blocking` / `TerminalBackend` 是管线本身要用的，不在此列。）
const CORE_SESSION_LAUNCH_FORBIDDEN: &[&str] = &[
    "tauri",
    "AppHandle",
    "AppState",
    "TerminalBackendState",
    "SessionCreator",
    "OrchestratorUi",
    "Emitter",
    "thread::spawn",
];

fn core_session_launch_dir() -> std::path::PathBuf {
    manifest_dir().join("../cc-panes-core/src/services/session_launch")
}

/// docs/121 3.3 边界护栏：从 `session_launch/mod.rs` 出发经模块声明递归收集文件，按 AST
/// 剔除 `#[cfg(test)]` 项与注释，剩下的生产代码不得出现 [`CORE_SESSION_LAUNCH_FORBIDDEN`]；
/// 目录里每个 `.rs` 都必须被声明（生产或测试），游离文件判失败。
#[test]
fn core_session_launch_production_is_free_of_desktop_dependencies() {
    let dir = core_session_launch_dir();
    let root = dir.join("mod.rs");
    let production = scan::scan_module_tree(&root);
    let production_files: Vec<_> = production.iter().map(|m| canonical(&m.path)).collect();
    for expected in [
        "mod.rs",
        "choices.rs",
        "create.rs",
        "dispatch_binding.rs",
        "event.rs",
        "lookup.rs",
        "ports.rs",
        "prompt.rs",
        "replay_account.rs",
        "rest_launch_history.rs",
        "runtime.rs",
        "service.rs",
        "spec.rs",
        "tasks.rs",
    ] {
        assert!(
            production_files.contains(&canonical(&dir.join(expected))),
            "{expected} 未作为生产代码被扫描: {production_files:?}"
        );
    }
    assert!(
        !production_files.contains(&canonical(&dir.join("service_tests.rs"))),
        "service_tests.rs 只在测试构建里编译，不该算生产代码"
    );
    for module in &production {
        for needle in CORE_SESSION_LAUNCH_FORBIDDEN {
            assert!(
                !module.production.contains(needle),
                "{} 的生产代码出现了 `{needle}`：桌面依赖不属于 core::session_launch",
                module.path.display()
            );
        }
    }

    let declared: Vec<_> = scan::declared_files(&root)
        .iter()
        .map(|path| canonical(path))
        .collect();
    let mut on_disk = Vec::new();
    rust_files_recursive(&dir, &mut on_disk);
    for file in on_disk {
        let file = canonical(&file);
        assert!(
            declared.contains(&file),
            "{} 没被任何 mod 声明（游离文件不会编译，也逃过了本护栏）；删掉或声明它",
            file.display()
        );
    }
}

/// docs/123 S6 第二片：`AppState`、`LateServices`、`CollabCtx` 的字段类型里不得出现
/// src-tauri / Tauri 专属类型——它们只能经端口 trait（`LaunchSessionBackend`、
/// `host_ports::*`、`OrchestratorUi` …）或宿主无关类型到达工具与 handler。
/// 只给桌面用的解析器在 `DesktopLateServices`（放在 `AppState.host` 类型表里）。
///
/// 规则（[`desktop_type_violations`]）：类型路径里任何一段
/// - 以 `tauri` 开头（`tauri::WebviewWindow`、`tauri_plugin_*::..`）；
/// - 以 `Tauri` 或 `Desktop` 开头（桌面端口实现：`TauriUi`、`TauriNotifier`、`TauriSessionCreator`、
///   `TauriBrowserControl`、`DesktopSessionBackend`、`DesktopLaunchEnvironment`、
///   `DesktopLateServices` …）；
/// - 或在 [`APP_STATE_FORBIDDEN_TYPES`] 里（src-tauri 服务与经 `use` 引入的 Tauri 类型）。
const APP_STATE_FORBIDDEN_TYPES: &[&str] = &[
    "AppHandle",
    "WebviewWindow",
    "Webview",
    "Window",
    "TerminalBackendState",
    "SessionCreator",
    "NotificationService",
    "CCChanService",
    "BotService",
    "AcpChatService",
    "BotMeshService",
    "NotifyPopupService",
    "HeavyJobGateState",
    "HeavyCommandRecorder",
    "BrowserTabManager",
];

/// 一个字段类型里违规的路径段（空 = 合格）。
fn desktop_type_violations(ty: &syn::Type) -> Vec<String> {
    use syn::visit::Visit;

    #[derive(Default)]
    struct Idents(Vec<String>);
    impl<'ast> Visit<'ast> for Idents {
        fn visit_path_segment(&mut self, segment: &'ast syn::PathSegment) {
            self.0.push(segment.ident.to_string());
            syn::visit::visit_path_segment(self, segment);
        }
    }

    let mut idents = Idents::default();
    idents.visit_type(ty);
    idents
        .0
        .into_iter()
        .filter(|ident| {
            ident.starts_with("tauri")
                || ident.starts_with("Tauri")
                || ident.starts_with("Desktop")
                || APP_STATE_FORBIDDEN_TYPES.contains(&ident.as_str())
        })
        .collect()
}

#[test]
fn desktop_type_rule_rejects_tauri_paths_and_desktop_adapters() {
    let ty = |src: &str| syn::parse_str::<syn::Type>(src).expect(src);
    for rejected in [
        "Arc<tauri::WebviewWindow>",
        "Arc<WebviewWindow>",
        "tauri::AppHandle",
        "Option<tauri_plugin_notification::NotificationBuilder>",
        "Arc<DesktopSessionBackend>",
        "Arc<DesktopLaunchEnvironment>",
        "Arc<ports::TauriUi>",
        "Arc<ports::TauriNotifier>",
        "Arc<dyn Fn(&TauriBrowserControl) + Send>",
        "ports::DesktopLateServices",
        "Late<crate::services::BotMeshService>",
        "Arc<TerminalBackendState>",
        "HashMap<String, Arc<crate::services::HeavyJobGateState>>",
    ] {
        assert!(
            !desktop_type_violations(&ty(rejected)).is_empty(),
            "`{rejected}` 应被判违规"
        );
    }
    for accepted in [
        "Arc<dyn LaunchSessionBackend>",
        "Arc<dyn ports::OrchestratorUi>",
        "Late<dyn host_ports::TurnClock>",
        "Late<cc_panes_core::services::WorkflowService>",
        "cc_panes_orchestrator::host_ports::HostExtensions",
        "Arc<TerminalService>",
        "crate::services::OrchestratorToken",
    ] {
        assert_eq!(
            desktop_type_violations(&ty(accepted)),
            Vec::<String>::new(),
            "`{accepted}` 是宿主无关类型"
        );
    }
}

#[test]
fn app_state_holds_no_desktop_types() {
    let mut checked = std::collections::BTreeSet::new();
    // S6 第三片起 AppState / CollabCtx / LateServices 定义在新 crate，两棵树都看。
    for module in all_orchestrator_modules() {
        for item in &module.ast.items {
            let syn::Item::Struct(item) = item else {
                continue;
            };
            let name = item.ident.to_string();
            if !matches!(name.as_str(), "AppState" | "LateServices" | "CollabCtx") {
                continue;
            }
            for field in &item.fields {
                let violations = desktop_type_violations(&field.ty);
                assert!(
                    violations.is_empty(),
                    "{name}.{} 的类型含 {violations:?}（{}）：桌面类型经端口 trait 进来",
                    field
                        .ident
                        .as_ref()
                        .map(ToString::to_string)
                        .unwrap_or_default(),
                    module.path.display()
                );
            }
            checked.insert(name);
        }
    }
    assert_eq!(
        checked.into_iter().collect::<Vec<_>>(),
        ["AppState", "CollabCtx", "LateServices"],
        "三个结构体都必须被扫到"
    );
}
