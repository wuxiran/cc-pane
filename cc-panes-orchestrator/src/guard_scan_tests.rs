//! `refactor_guard_scan` 的单元测试：用临时目录里的小模块树验证扫描器本身。
use crate::guard_scan as scan;
use std::path::Path;

fn write(dir: &Path, relative: &str, content: &str) {
    let path = dir.join(relative);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, content).unwrap();
}

fn production(source: &str) -> String {
    scan::production_source(source).expect("parse")
}

#[test]
fn cfg_test_module_with_any_name_is_stripped() {
    let text = production(
        "fn keep_me() {}\n\
         #[cfg(test)]\n\
         mod browser_instruction_tests {\n    fn hidden_marker() {}\n}\n\
         #[cfg(all(test, unix))]\n\
         fn hidden_all_marker() {}\n\
         #[cfg(not(test))]\n\
         fn not_test_marker() {}\n",
    );
    assert!(text.contains("fn keep_me()"));
    assert!(!text.contains("hidden_marker"), "{text}");
    assert!(!text.contains("browser_instruction_tests"), "{text}");
    assert!(!text.contains("hidden_all_marker"), "{text}");
    assert!(
        text.contains("not_test_marker"),
        "cfg(not(test)) 是生产代码"
    );
}

#[test]
fn production_code_after_a_test_module_is_kept() {
    let text = production(
        "#[cfg(test)]\nmod tests {\n    fn t() {}\n}\n\n\
         fn after_tests_marker() {}\n\
         struct S;\n\
         impl S {\n    #[cfg(test)]\n    fn test_only_method() {}\n    fn real_method() {}\n}\n",
    );
    assert!(text.contains("fn after_tests_marker()"), "{text}");
    assert!(text.contains("fn real_method()"), "{text}");
    assert!(!text.contains("test_only_method"), "{text}");
    assert!(!text.contains("fn t()"), "{text}");
}

#[test]
fn comments_are_stripped_but_literals_are_not() {
    let text = production(
        "// fn line_comment_ghost() {}\n\
         /* fn block_ghost() {} /* nested_ghost */ still_ghost */\n\
         /// doc_ghost\n\
         fn real() -> &'static str {\n    let _q = '\"'; // after_char_ghost\n    let _l: &'static str = \"x\";\n    \"// not a comment\"\n}\n\
         const RAW: &str = r#\"/* raw literal */\"#;\n",
    );
    for ghost in [
        "line_comment_ghost",
        "block_ghost",
        "nested_ghost",
        "still_ghost",
        "doc_ghost",
        "after_char_ghost",
    ] {
        assert!(!text.contains(ghost), "{ghost} 应被当作注释剔除:\n{text}");
    }
    assert!(text.contains("\"// not a comment\""), "{text}");
    assert!(text.contains("r#\"/* raw literal */\"#"), "{text}");
    assert!(text.contains("let _q = '\"';"), "{text}");
}

#[test]
fn only_declared_modules_are_collected() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(
        root,
        "root.rs",
        "mod flat;\n\
         #[path = \"root/sub/pathed.rs\"]\n\
         mod pathed;\n\
         #[cfg(test)]\n\
         #[path = \"root/guard.rs\"]\n\
         mod guard;\n\
         // mod commented_out;\n",
    );
    write(root, "root/flat.rs", "fn flat_marker() {}\n");
    write(
        root,
        "root/sub/pathed.rs",
        "mod inner;\nfn pathed_marker() {}\n",
    );
    // #[path] 载入的文件是目录所有者：`mod inner;` 在同目录找。
    write(root, "root/sub/inner.rs", "fn inner_marker() {}\n");
    write(root, "root/guard.rs", "fn guard_marker() {}\n");
    write(root, "root/commented_out.rs", "fn commented_marker() {}\n");
    write(root, "root/stray.rs", "fn stray_marker() {}\n");

    let modules = scan::scan_module_tree(&root.join("root.rs"));
    let names: Vec<String> = modules.iter().map(|m| m.module_path.join("::")).collect();
    assert_eq!(names, ["", "flat", "pathed", "pathed::inner"]);
    let all: String = modules.iter().map(|m| m.production.as_str()).collect();
    for marker in ["flat_marker", "pathed_marker", "inner_marker"] {
        assert!(all.contains(marker), "{marker}");
    }
    for marker in ["guard_marker", "commented_marker", "stray_marker"] {
        assert!(!all.contains(marker), "{marker} 不是生产模块");
    }
}

#[test]
fn declared_files_include_test_modules_but_not_strays() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(
        root,
        "root/mod.rs",
        "mod a;\n\
         #[cfg(test)]\n\
         mod fixtures;\n\
         // mod commented_out;\n",
    );
    write(root, "root/a.rs", "mod b;\n");
    write(root, "root/a/b.rs", "fn nested() {}\n");
    write(root, "root/fixtures.rs", "fn fixture() {}\n");
    write(root, "root/commented_out.rs", "fn ghost() {}\n");
    write(root, "root/x/stray.rs", "fn stray() {}\n");

    let mut declared: Vec<String> = scan::declared_files(&root.join("root/mod.rs"))
        .iter()
        .map(|path| {
            path.strip_prefix(root)
                .unwrap()
                .display()
                .to_string()
                .replace('\\', "/")
        })
        .collect();
    declared.sort();
    assert_eq!(
        declared,
        [
            "root/a.rs",
            "root/a/b.rs",
            "root/fixtures.rs",
            "root/mod.rs"
        ]
    );
}

#[test]
fn route_calls_capture_methods_multiline_and_qualified_consts() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(
        root,
        "root.rs",
        "mod child;\n\
         const LOCAL: &str = \"/root-local\";\n\
         fn build() {\n\
         \x20   Router::new()\n\
         \x20       .route(\"/a\", post(h))\n\
         \x20       .route(\n            \"/multi\",\n            get(h).post(h2),\n        )\n\
         \x20       // .route(\"/ghost\", get(h))\n\
         \x20       .route(LOCAL, get(h))\n\
         \x20       .route(child::CHILD, delete(h))\n\
         \x20       .route(child::LOCAL, put(h))\n\
         \x20       .nest_service(\"/n\", svc);\n\
         }\n\
         #[cfg(test)]\n\
         fn test_router() { Router::new().route(\"/test-only\", get(h)); }\n",
    );
    write(
        root,
        "root/child.rs",
        "pub(super) const CHILD: &str = \"/child\";\npub(super) const LOCAL: &str = \"/child-local\";\n",
    );
    let modules = scan::scan_module_tree(&root.join("root.rs"));
    let consts = scan::string_consts(&modules);
    let mut routes: Vec<String> = scan::route_calls(&modules)
        .into_iter()
        .map(|call| {
            let path = match &call.path {
                scan::PathArg::Literal(value) => value.clone(),
                scan::PathArg::Path(path) => {
                    let qualified = scan::qualify_path(&call.module_path, path, &[]).unwrap();
                    consts[&qualified.join("::")].clone()
                }
                scan::PathArg::Other(text) => text.clone(),
            };
            format!("{} {} {path}", call.call, call.methods.join(","))
        })
        .collect();
    routes.sort();
    assert_eq!(
        routes,
        [
            "nest_service  /n",
            "route DELETE /child",
            "route GET /root-local",
            "route GET,POST /multi",
            "route POST /a",
            "route PUT /child-local",
        ]
    );
}

#[test]
fn qualify_path_handles_self_super_and_crate() {
    let module = vec!["a".to_string(), "b".to_string()];
    let parse = |text: &str| syn::parse_str::<syn::Path>(text).unwrap();
    let root = ["services", "orchestrator_service"];
    assert_eq!(
        scan::qualify_path(&module, &parse("X"), &root).unwrap(),
        ["a", "b", "X"]
    );
    assert_eq!(
        scan::qualify_path(&module, &parse("self::X"), &root).unwrap(),
        ["a", "b", "X"]
    );
    assert_eq!(
        scan::qualify_path(&module, &parse("super::c::X"), &root).unwrap(),
        ["a", "c", "X"]
    );
    assert_eq!(
        scan::qualify_path(
            &module,
            &parse("crate::services::orchestrator_service::d::X"),
            &root
        )
        .unwrap(),
        ["d", "X"]
    );
    assert!(scan::qualify_path(&module, &parse("crate::other::X"), &root).is_err());
}

#[test]
fn declared_tools_reports_same_name_within_one_router() {
    let modules = vec![scan::ScannedModule {
        path: "x.rs".into(),
        module_path: Vec::new(),
        production: String::new(),
        ast: syn::parse_file(
            "#[tool_router(router = alpha_router, vis = \"pub(super)\")]\n\
             impl H {\n\
             \x20   #[tool]\n    async fn one(&self) {}\n\
             \x20   #[tool(name = \"one\", description = \"dup\")]\n    async fn two(&self) {}\n\
             \x20   fn helper(&self) {}\n\
             }\n\
             #[tool_router]\n\
             impl H {\n    #[tool]\n    async fn three(&self) {}\n}\n",
        )
        .unwrap(),
    }];
    let declared = scan::declared_tools(&modules);
    assert_eq!(declared["alpha_router"], ["one", "one"]);
    assert_eq!(declared["tool_router"], ["three"]);
}
