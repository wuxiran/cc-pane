//! MCP 工具目录的 crate 级 golden（docs/123 §8.4.2「golden 怎么保证两个宿主一致」）。
//!
//! S8b-0 起全部 133 个工具的声明都在本 crate，`McpToolHandler::router_for_surface` 不再接受
//! 宿主注入的路由，所以只靠本 crate 就能产出完整的 `tools/list`。列表与宿主端口无关：
//! 生产 `list_tools` 返回的就是 `for_surface` 里 `router_for_surface(surface)` 的
//! `list_all()`，构造时不读 `AppState` 的任何端口（策略、进门、`UiToolHost` 只作用于调用）。
//! src-tauri 的 `refactor_guard_tests::mcp_tool_catalog_matches_golden` 读同一个文件。
//!
//! 重新生成：`UPDATE_GOLDEN=1 cargo test -p cc-panes-orchestrator catalog_golden`。
use crate::service::host_surface::{DESKTOP_HOSTED_TOOLS, DESKTOP_OWNED_TOOLS};
use crate::service::{McpSurface, McpToolHandler, MCP_SURFACE_MOUNTS};
use std::path::{Path, PathBuf};

fn golden_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/mcp_tool_catalog.golden.json")
}

/// 按生产挂载表出快照（与 src-tauri 护栏同一推导、同一序列化）。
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

#[test]
fn crate_alone_produces_the_golden_tool_catalog() {
    let actual = catalog_json();
    if std::env::var_os("UPDATE_GOLDEN").is_some() {
        std::fs::write(golden_path(), &actual).expect("write golden");
        return;
    }
    let expected = std::fs::read_to_string(golden_path())
        .expect("read golden")
        .replace("\r\n", "\n");
    if actual != expected {
        let first_diff = actual
            .lines()
            .zip(expected.lines())
            .position(|(a, e)| a != e)
            .unwrap_or_else(|| actual.lines().count().min(expected.lines().count()));
        panic!(
            "MCP 工具目录与 golden 不一致（第 {} 行起）；确属有意变更请用 UPDATE_GOLDEN=1 重新生成。\n actual: {:?}\n golden: {:?}",
            first_diff + 1,
            actual.lines().nth(first_diff),
            expected.lines().nth(first_diff),
        );
    }
}

fn golden_names(surface: &str) -> Vec<String> {
    let golden: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(golden_path()).expect("read golden"))
            .expect("golden is JSON");
    golden[surface]
        .as_array()
        .expect("surface list")
        .iter()
        .map(|tool| tool["name"].as_str().expect("name").to_string())
        .collect()
}

/// §8.4.2 转发规则：D ⊆ golden（全量面）。
#[test]
fn desktop_owned_tools_are_in_the_golden_catalog() {
    let full = golden_names("full");
    assert_eq!(full.len(), 135);
    for tool in DESKTOP_OWNED_TOOLS {
        assert!(full.iter().any(|name| name == tool), "{tool} ∉ golden");
    }
}

/// 函数体只在桌面的 17 个工具：crate 里的声明只做一件事，交给 `UiToolHost`。
/// 按 AST 检查 `desktop_owned/` 下每个 `#[tool]` 方法的函数体恰好是
/// `self.run_ui_tool(call).await`，且这些方法的名字恰好是 [`DESKTOP_HOSTED_TOOLS`]。
#[test]
fn desktop_hosted_declarations_only_forward_to_the_port() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/service/desktop_owned");
    let mut declared = Vec::new();
    for file in ["bot_tools.rs", "mesh_tools.rs", "browser_tools.rs"] {
        let source = std::fs::read_to_string(dir.join(file)).expect("read declarations");
        let ast = syn::parse_file(&source).expect("parse declarations");
        for item in ast.items {
            let syn::Item::Impl(block) = item else {
                continue;
            };
            for item in block.items {
                let syn::ImplItem::Fn(method) = item else {
                    continue;
                };
                if !method.attrs.iter().any(|attr| attr.path().is_ident("tool")) {
                    continue;
                }
                let name = method.sig.ident.to_string();
                let body = &method.block.stmts;
                let only_forward = matches!(body.as_slice(), [syn::Stmt::Expr(expr, None)]
                    if is_run_ui_tool_call(expr));
                assert!(only_forward, "{file}: {name} 的函数体只能交给 UiToolHost");
                declared.push(name);
            }
        }
    }
    declared.sort();
    let mut hosted: Vec<String> = DESKTOP_HOSTED_TOOLS.iter().map(|s| s.to_string()).collect();
    hosted.sort();
    assert_eq!(declared, hosted);
}

/// `self.run_ui_tool(call).await`
fn is_run_ui_tool_call(expr: &syn::Expr) -> bool {
    let is_ident = |expr: &syn::Expr, name: &str| matches!(expr, syn::Expr::Path(path) if path.path.is_ident(name));
    let syn::Expr::Await(awaited) = expr else {
        return false;
    };
    let syn::Expr::MethodCall(call) = awaited.base.as_ref() else {
        return false;
    };
    call.method == "run_ui_tool"
        && is_ident(&call.receiver, "self")
        && call.args.len() == 1
        && is_ident(&call.args[0], "call")
}
