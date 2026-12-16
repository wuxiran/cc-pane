use super::*;

fn read(path: &Path) -> Value {
    serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap()
}

fn desired(pairs: &[(&str, Value)]) -> BTreeMap<String, Value> {
    pairs
        .iter()
        .map(|(name, value)| (name.to_string(), value.clone()))
        .collect()
}

fn ccpanes() -> Value {
    json!({ "command": "/opt/cc-panes-ctl", "args": ["mcp-proxy"] })
}

#[test]
fn merge_preserves_user_entries_and_is_idempotent() {
    let temp = tempfile::tempdir().unwrap();
    let config = global_config_path(&temp.path().join(".gemini"));
    fs::create_dir_all(config.parent().unwrap()).unwrap();
    let user = json!({ "command": "/bin/echo", "args": ["hi"], "disabled": false });
    fs::write(
        &config,
        serde_json::to_string(&json!({ "mcpServers": { "fs": user.clone() }, "other": 1 }))
            .unwrap(),
    )
    .unwrap();
    let receipt = receipt_path(&temp.path().join("data"), &config);
    let want = desired(&[
        ("ccpanes", ccpanes()),
        (
            "cc-memory",
            json!({ "serverUrl": "http://127.0.0.1:1/mcp" }),
        ),
    ]);

    let first = sync_global(&config, &receipt, &want).unwrap();
    assert!(first.written);
    assert_eq!(first.injected, 2);
    let doc = read(&config);
    assert_eq!(doc["mcpServers"]["fs"], user);
    assert_eq!(doc["other"], 1);
    assert_eq!(doc["mcpServers"]["ccpanes"], ccpanes());
    let backup = first
        .backup
        .expect("first write into a user file is backed up");
    assert!(read(&backup)["mcpServers"].get("ccpanes").is_none());
    assert_eq!(read(&receipt)["servers"], json!(["cc-memory", "ccpanes"]));

    let before = fs::read_to_string(&config).unwrap();
    let again = sync_global(&config, &receipt, &want).unwrap();
    assert!(!again.written);
    assert_eq!(again.injected, 0);
    assert!(again.backup.is_none());
    assert_eq!(fs::read_to_string(&config).unwrap(), before);
}

#[test]
fn only_owned_entries_are_removed_and_user_collisions_are_skipped() {
    let temp = tempfile::tempdir().unwrap();
    let config = global_config_path(&temp.path().join("gem"));
    fs::create_dir_all(config.parent().unwrap()).unwrap();
    let user_shared = json!({ "serverUrl": "https://mine.example/mcp" });
    fs::write(
        &config,
        serde_json::to_string(&json!({ "mcpServers": { "shared": user_shared.clone() } })).unwrap(),
    )
    .unwrap();
    let receipt = receipt_path(&temp.path().join("data"), &config);
    let want = desired(&[
        ("ccpanes", ccpanes()),
        ("shared", json!({ "serverUrl": "http://127.0.0.1:2/mcp" })),
    ]);
    let outcome = sync_global(&config, &receipt, &want).unwrap();
    assert_eq!(outcome.foreign_collisions, vec!["shared".to_string()]);
    assert_eq!(read(&config)["mcpServers"]["shared"], user_shared);
    assert_eq!(read(&receipt)["servers"], json!(["ccpanes"]));

    // 用户手动 disable 了 ccpanes：我们更新时保持关闭
    let mut doc = read(&config);
    doc["mcpServers"]["ccpanes"]["disabled"] = json!(true);
    fs::write(&config, doc.to_string()).unwrap();
    sync_global(&config, &receipt, &want).unwrap();
    assert_eq!(read(&config)["mcpServers"]["ccpanes"]["disabled"], true);

    // 本次不要任何 MCP：只移除收据里的，用户的同名条目原样
    let outcome = sync_global(&config, &receipt, &BTreeMap::new()).unwrap();
    assert_eq!(outcome.removed, 1);
    let doc = read(&config);
    assert!(doc["mcpServers"].get("ccpanes").is_none());
    assert_eq!(doc["mcpServers"]["shared"], user_shared);
    assert_eq!(read(&receipt)["servers"], json!([]));
}

#[test]
fn missing_or_empty_file_is_created_and_corrupt_file_is_left_alone() {
    let temp = tempfile::tempdir().unwrap();
    let config = global_config_path(&temp.path().join("gem"));
    let receipt = receipt_path(&temp.path().join("data"), &config);
    // 什么都不要、也没文件：不凭空建
    assert!(
        !sync_global(&config, &receipt, &BTreeMap::new())
            .unwrap()
            .written
    );
    assert!(!config.exists());

    fs::create_dir_all(config.parent().unwrap()).unwrap();
    fs::write(&config, "").unwrap();
    let outcome = sync_global(&config, &receipt, &desired(&[("ccpanes", ccpanes())])).unwrap();
    assert!(outcome.written && outcome.backup.is_none());
    assert_eq!(read(&config)["mcpServers"]["ccpanes"], ccpanes());

    fs::write(&config, "{ not json").unwrap();
    let outcome = sync_global(&config, &receipt, &BTreeMap::new()).unwrap();
    assert!(!outcome.written);
    assert_eq!(fs::read_to_string(&config).unwrap(), "{ not json");
}

#[test]
fn receipt_is_per_config_path() {
    let data = Path::new("/data");
    assert_ne!(
        receipt_path(data, Path::new("/a/config/mcp_config.json")),
        receipt_path(data, Path::new("/b/config/mcp_config.json"))
    );
}
