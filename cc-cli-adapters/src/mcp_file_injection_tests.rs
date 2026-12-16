use super::*;
use std::collections::HashMap;

fn desired(entries: &[(&str, Value)]) -> BTreeMap<String, Value> {
    entries
        .iter()
        .map(|(name, value)| (name.to_string(), value.clone()))
        .collect()
}

fn stdio_entry(command: &str) -> Value {
    json!({ "command": command, "args": [], "env": {} })
}

fn read_servers(path: &Path) -> BTreeMap<String, Value> {
    let text = fs::read_to_string(path).expect("target exists");
    let value: Value = serde_json::from_str(&text).expect("valid json");
    value["mcpServers"]
        .as_object()
        .expect("mcpServers object")
        .clone()
        .into_iter()
        .collect()
}

#[test]
fn no_op_when_nothing_to_inject() {
    let dir = tempfile::tempdir().unwrap();
    let outcome =
        sync_project_mcp_file("omp", dir.path(), &[".omp", "mcp.json"], &BTreeMap::new()).unwrap();
    assert!(!outcome.written);
    assert!(!dir.path().join(".omp").join("mcp.json").exists());
    assert!(
        !dir.path().join(".omp").exists(),
        "must not create stray dirs"
    );
}

#[test]
fn injects_creates_guard_and_receipt() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join(".omp").join("mcp.json");
    let wanted = desired(&[("ctx7", stdio_entry("npx")), ("dash", stdio_entry("node"))]);

    let outcome = sync_project_mcp_file("omp", dir.path(), &[".omp", "mcp.json"], &wanted).unwrap();

    assert!(outcome.written);
    assert_eq!(outcome.injected, 2);
    let servers = read_servers(&target);
    assert_eq!(servers.keys().collect::<Vec<_>>(), vec!["ctx7", "dash"]);
    // token 守卫与收据
    let guard = fs::read_to_string(dir.path().join(".omp").join(".gitignore")).unwrap();
    assert!(guard.contains("mcp.json"));
    let receipt = fs::read_to_string(receipt_path(dir.path(), "omp")).unwrap();
    assert!(receipt.contains("ctx7") && receipt.contains("dash"));
    let ccpanes_guard = fs::read_to_string(dir.path().join(".ccpanes").join(".gitignore"))
        .expect(".ccpanes guard written");
    assert!(ccpanes_guard.contains(".cache/"));
}

#[test]
fn idempotent_second_sync_does_not_write() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join(".omp").join("mcp.json");
    let wanted = desired(&[("ctx7", stdio_entry("npx"))]);
    sync_project_mcp_file("omp", dir.path(), &[".omp", "mcp.json"], &wanted).unwrap();
    let first = fs::read_to_string(&target).unwrap();

    let outcome = sync_project_mcp_file("omp", dir.path(), &[".omp", "mcp.json"], &wanted).unwrap();

    assert!(!outcome.written, "semantic no-change must skip the write");
    assert_eq!(fs::read_to_string(&target).unwrap(), first);
    assert!(!target.with_extension("json.bak").exists());
}

#[test]
fn preserves_user_entries_and_other_top_level_keys() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join(".omp").join("mcp.json");
    fs::create_dir_all(target.parent().unwrap()).unwrap();
    fs::write(
        &target,
        json!({
            "$schema": "https://example.com/schema.json",
            "mcpServers": {
                "mine": { "command": "user-own-server" },
                "ctx7": { "command": "user-version-of-ctx7" },
            }
        })
        .to_string(),
    )
    .unwrap();

    let wanted = desired(&[("ctx7", stdio_entry("npx")), ("dash", stdio_entry("node"))]);
    let outcome = sync_project_mcp_file("omp", dir.path(), &[".omp", "mcp.json"], &wanted).unwrap();

    assert!(outcome.written);
    assert_eq!(outcome.foreign_collisions, vec!["ctx7".to_string()]);
    let text = fs::read_to_string(&target).unwrap();
    let value: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(value["$schema"], "https://example.com/schema.json");
    // 用户同名条目原样保留，用户独有条目不受影响，新条目正常注入
    assert_eq!(
        value["mcpServers"]["ctx7"]["command"],
        "user-version-of-ctx7"
    );
    assert_eq!(value["mcpServers"]["mine"]["command"], "user-own-server");
    assert_eq!(value["mcpServers"]["dash"]["command"], "node");
    // 收据只含真正由我们写入的名字
    let receipt = fs::read_to_string(receipt_path(dir.path(), "omp")).unwrap();
    assert!(receipt.contains("dash") && !receipt.contains("ctx7"));
}

#[test]
fn removes_stale_managed_entries_and_keeps_user_ones() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join(".jcode").join("mcp.json");
    let first = desired(&[("ctx7", stdio_entry("npx")), ("dash", stdio_entry("node"))]);
    sync_project_mcp_file("jcode", dir.path(), &[".jcode", "mcp.json"], &first).unwrap();

    // 第二次只剩 dash（策略收缩）：ctx7 被移除
    let second = desired(&[("dash", stdio_entry("node"))]);
    let outcome =
        sync_project_mcp_file("jcode", dir.path(), &[".jcode", "mcp.json"], &second).unwrap();

    assert!(outcome.written);
    assert_eq!(outcome.removed, 1);
    let servers = read_servers(&target);
    assert_eq!(servers.keys().collect::<Vec<_>>(), vec!["dash"]);
    assert!(
        target.with_extension("json.bak").exists(),
        "backup before rewrite"
    );
}

#[test]
fn empty_sync_clears_everything_we_own() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join(".omp").join("mcp.json");
    let wanted = desired(&[("ctx7", stdio_entry("npx"))]);
    sync_project_mcp_file("omp", dir.path(), &[".omp", "mcp.json"], &wanted).unwrap();

    let outcome =
        sync_project_mcp_file("omp", dir.path(), &[".omp", "mcp.json"], &BTreeMap::new()).unwrap();

    assert!(outcome.written);
    assert_eq!(outcome.removed, 1);
    let servers = read_servers(&target);
    assert!(servers.is_empty());
    let receipt: Value =
        serde_json::from_str(&fs::read_to_string(receipt_path(dir.path(), "omp")).unwrap())
            .unwrap();
    assert_eq!(receipt["servers"], json!([]));
}

#[test]
fn corrupt_target_is_left_untouched() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join(".omp").join("mcp.json");
    fs::create_dir_all(target.parent().unwrap()).unwrap();
    fs::write(&target, "{ not json").unwrap();

    let outcome = sync_project_mcp_file(
        "omp",
        dir.path(),
        &[".omp", "mcp.json"],
        &desired(&[("ctx7", stdio_entry("npx"))]),
    )
    .unwrap();

    assert!(!outcome.written);
    assert_eq!(fs::read_to_string(&target).unwrap(), "{ not json");
}

#[test]
fn corrupt_receipt_downgrades_to_conservative_no_ownership() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join(".omp").join("mcp.json");
    sync_project_mcp_file(
        "omp",
        dir.path(),
        &[".omp", "mcp.json"],
        &desired(&[("ctx7", stdio_entry("npx"))]),
    )
    .unwrap();
    fs::write(receipt_path(dir.path(), "omp"), "garbage").unwrap();

    // 收据坏了：既有条目按用户所有处理 → 同名 desired 变 collision，不覆盖
    let outcome = sync_project_mcp_file(
        "omp",
        dir.path(),
        &[".omp", "mcp.json"],
        &desired(&[("ctx7", json!({ "command": "ccpanes-version" }))]),
    )
    .unwrap();

    assert!(!outcome.written);
    assert_eq!(outcome.foreign_collisions, vec!["ctx7".to_string()]);
    let servers = read_servers(&target);
    assert_eq!(servers["ctx7"]["command"], "npx", "user data must survive");
}

#[test]
fn existing_user_gitignore_is_extended_not_clobbered() {
    let dir = tempfile::tempdir().unwrap();
    let tool_dir = dir.path().join(".omp");
    fs::create_dir_all(&tool_dir).unwrap();
    fs::write(tool_dir.join(".gitignore"), "*.log\n").unwrap();

    sync_project_mcp_file(
        "omp",
        dir.path(),
        &[".omp", "mcp.json"],
        &desired(&[("ctx7", stdio_entry("npx"))]),
    )
    .unwrap();

    let guard = fs::read_to_string(tool_dir.join(".gitignore")).unwrap();
    assert!(guard.starts_with("*.log"), "user content preserved");
    assert!(guard.contains("mcp.json"));
}

#[test]
fn user_gitignore_already_covering_mcp_json_is_not_touched() {
    let dir = tempfile::tempdir().unwrap();
    let tool_dir = dir.path().join(".omp");
    fs::create_dir_all(&tool_dir).unwrap();
    fs::write(tool_dir.join(".gitignore"), "mcp.json\n").unwrap();
    let before = fs::read_to_string(tool_dir.join(".gitignore")).unwrap();

    sync_project_mcp_file(
        "omp",
        dir.path(),
        &[".omp", "mcp.json"],
        &desired(&[("ctx7", stdio_entry("npx"))]),
    )
    .unwrap();

    assert_eq!(
        fs::read_to_string(tool_dir.join(".gitignore")).unwrap(),
        before
    );
}

#[test]
fn server_name_validation_matches_omp_schema() {
    assert!(is_valid_server_name("context-7"));
    assert!(is_valid_server_name("ctx_7.x"));
    assert!(!is_valid_server_name("has space"));
    assert!(!is_valid_server_name("slash/no"));
    assert!(!is_valid_server_name(""));
    assert!(!is_valid_server_name(&"x".repeat(101)));
}

fn ctx_fixture() -> CliAdapterContext {
    CliAdapterContext {
        session_id: "s1".to_string(),
        project_path: "/repo".to_string(),
        workspace_path: None,
        provider: None,
        executable_override: None,
        adapter_options: HashMap::new(),
        resume_id: None,
        issued_session_id: None,
        skip_mcp: false,
        skip_ccpanes_mcp: false,
        yolo_mode: false,
        append_system_prompt: None,
        initial_prompt: None,
        orchestrator_port: Some(3100),
        orchestrator_token: Some("tok".to_string()),
        launch_id: None,
        data_dir: PathBuf::from("/tmp/data"),
        shared_mcp_urls: HashMap::new(),
        shared_mcp_stdio: BTreeMap::new(),
        shared_mcp_remote: Default::default(),
        hub_covered_mcp_servers: Vec::new(),
        allowed_mcp_server_ids: Vec::new(),
        disable_unlisted_mcp_servers: false,
        skill_mount_paths: Vec::new(),
        workspace_mcp_servers: BTreeMap::new(),
    }
}

#[test]
fn collect_merges_layers_shared_and_ccpanes_in_priority_order() {
    let mut ctx = ctx_fixture();
    ctx.workspace_mcp_servers = BTreeMap::from([
        ("layer-stdio".to_string(), stdio_entry("layer-cmd")),
        ("cc7".to_string(), stdio_entry("shared-source")),
    ]);
    ctx.shared_mcp_urls =
        HashMap::from([("cc7".to_string(), "http://127.0.0.1:3101/mcp".to_string())]);

    let collected = collect_mcp_servers(
        &ctx,
        &CollectOptions {
            stdio_only: false,
            ccpanes_entry: Some(ccpanes_http_entry(3100, "tok")),
        },
    );

    // 共享 HTTP 覆盖同名层条目（与 claude.rs 合并顺序一致）
    assert_eq!(collected.servers["cc7"]["type"], "http");
    assert_eq!(collected.servers["cc7"]["url"], "http://127.0.0.1:3101/mcp");
    assert_eq!(collected.servers["layer-stdio"]["command"], "layer-cmd");
    assert_eq!(
        collected.servers["ccpanes"]["url"],
        "http://127.0.0.1:3100/mcp?token=tok"
    );
    assert!(collected.skipped_http_layer_entries.is_empty());
}

#[test]
fn collect_stdio_only_skips_http_and_uses_shared_stdio_specs() {
    let mut ctx = ctx_fixture();
    ctx.workspace_mcp_servers = BTreeMap::from([
        ("layer-stdio".to_string(), stdio_entry("layer-cmd")),
        (
            "layer-http".to_string(),
            json!({ "type": "http", "url": "https://remote/mcp" }),
        ),
    ]);
    ctx.shared_mcp_urls = HashMap::from([
        ("cc7".to_string(), "http://127.0.0.1:3101/mcp".to_string()),
        (
            "remote-only".to_string(),
            "http://127.0.0.1:3102/mcp".to_string(),
        ),
    ]);
    ctx.shared_mcp_stdio = BTreeMap::from([(
        "cc7".to_string(),
        json!({ "command": "npx", "args": ["-y", "ctx7"], "env": {} }),
    )]);

    let collected = collect_mcp_servers(
        &ctx,
        &CollectOptions {
            stdio_only: true,
            ccpanes_entry: Some(json!({ "command": "cc-panes-ctl", "args": ["mcp-proxy"] })),
        },
    );

    assert_eq!(collected.servers["layer-stdio"]["command"], "layer-cmd");
    assert!(!collected.servers.contains_key("layer-http"));
    assert_eq!(
        collected.skipped_http_layer_entries,
        vec!["layer-http".to_string()]
    );
    assert_eq!(collected.servers["cc7"]["command"], "npx");
    assert!(!collected.servers.contains_key("remote-only"));
    assert_eq!(
        collected.skipped_shared_without_stdio,
        vec!["remote-only".to_string()]
    );
    assert_eq!(collected.servers["ccpanes"]["command"], "cc-panes-ctl");
}

#[test]
fn collect_returns_empty_for_skip_mcp() {
    let mut ctx = ctx_fixture();
    ctx.skip_mcp = true;
    ctx.workspace_mcp_servers = BTreeMap::from([("a".to_string(), stdio_entry("x"))]);
    let collected = collect_mcp_servers(
        &ctx,
        &CollectOptions {
            stdio_only: false,
            ccpanes_entry: Some(ccpanes_http_entry(1, "t")),
        },
    );
    assert!(collected.servers.is_empty());
}

#[test]
fn collect_honors_isolation_allowlist() {
    let mut ctx = ctx_fixture();
    ctx.workspace_mcp_servers = BTreeMap::from([
        ("kept".to_string(), stdio_entry("a")),
        ("dropped".to_string(), stdio_entry("b")),
    ]);
    ctx.disable_unlisted_mcp_servers = true;
    ctx.allowed_mcp_server_ids = vec!["kept".to_string()];

    let collected = collect_mcp_servers(
        &ctx,
        &CollectOptions {
            stdio_only: false,
            ccpanes_entry: None,
        },
    );

    assert!(collected.servers.contains_key("kept"));
    assert!(!collected.servers.contains_key("dropped"));
}

#[test]
fn ccpanes_entry_has_no_launch_id_and_carries_auth_header() {
    let entry = ccpanes_http_entry(3100, "tok");
    assert_eq!(entry["url"], "http://127.0.0.1:3100/mcp?token=tok");
    assert_eq!(entry["headers"]["Authorization"], "Bearer tok");
}
