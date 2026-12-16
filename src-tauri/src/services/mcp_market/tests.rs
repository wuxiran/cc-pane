use super::*;

#[test]
fn curated_has_no_magpie_servers_and_every_entry_can_be_installed() {
    assert_eq!(curated().len(), 27);
    for server in curated() {
        assert!(!server.id.starts_with("magpie"), "{}", server.id);
        assert!(!server.description_zh.is_empty(), "{}", server.id);
        assert!(
            !server.url.is_empty() || !server.command.is_empty(),
            "{} has nothing to run",
            server.id
        );
    }
}

#[test]
fn popular_snapshot_converts_and_dedupes_against_curated() {
    let list = popular();
    assert!(list.len() > 300, "only {} converted", list.len());
    let curated_keys: HashSet<String> = curated().iter().map(server_key).collect();
    assert!(list
        .iter()
        .all(|server| !curated_keys.contains(&server_key(server))));
}

#[test]
fn short_name_strips_mcp_affixes() {
    assert_eq!(short_name("io.github.upstash/context7-mcp"), "context7");
    assert_eq!(short_name("x/mcp-server-postgres"), "postgres");
    assert_eq!(short_name("x/@@@"), "server");
}

#[test]
fn registry_prefers_remote_and_turns_placeholders_into_inputs() {
    let registry: RegistryServer = serde_json::from_value(serde_json::json!({
        "name": "io.github.acme/foo-mcp",
        "repository": { "url": "https://github.com/acme/foo" },
        "remotes": [{ "type": "streamable-http", "url": "https://foo.dev/mcp", "headers": [
            { "name": "Authorization", "value": "Bearer {token}", "isRequired": true, "isSecret": true },
            { "name": "X-Fixed", "value": "1" }
        ]}],
        "packages": [{ "registryType": "npm", "identifier": "foo" }]
    }))
    .unwrap();
    let server = from_registry(&registry).unwrap();
    assert_eq!(server.name, "foo");
    assert_eq!(server.transport, "http");
    assert_eq!(server.headers.get("X-Fixed").map(String::as_str), Some("1"));
    assert_eq!(server.inputs[0].format, "Bearer {}");
    assert!(server.inputs[0].secret);
    assert_eq!(server.icon, "https://github.com/acme.png?size=96");
}

#[test]
fn registry_package_rules() {
    let required_named: RegistryServer = serde_json::from_value(serde_json::json!({
        "name": "a/b",
        "packages": [{ "registryType": "npm", "identifier": "b",
          "packageArguments": [{ "type": "named", "name": "--key", "isRequired": true }] }]
    }))
    .unwrap();
    assert!(from_registry(&required_named).is_none());

    let oci: RegistryServer = serde_json::from_value(serde_json::json!({
        "name": "a/c",
        "packages": [{ "registryType": "oci", "identifier": "img",
          "environmentVariables": [{ "name": "K", "isRequired": true, "isSecret": true }] }]
    }))
    .unwrap();
    let server = from_registry(&oci).unwrap();
    assert_eq!(server.args, vec!["run", "-i", "--rm", "-e", "K", "img"]);
    assert_eq!(server.runs, "docker");
}

#[test]
fn registry_response_drops_inactive_and_ranks_exact_name_first() {
    let body = serde_json::json!({ "servers": [
        { "server": { "name": "a/postgres-helper", "packages": [{ "registryType": "npm", "identifier": "h" }] } },
        { "server": { "name": "b/postgres", "packages": [{ "registryType": "npm", "identifier": "p" }] } },
        { "server": { "name": "c/postgres-old", "packages": [{ "registryType": "npm", "identifier": "o" }] },
          "_meta": { REGISTRY_STATUS_KEY: { "status": "deleted" } } }
    ]});
    let names: Vec<String> = parse_registry_response(&body, "postgres")
        .into_iter()
        .map(|s| s.name)
        .collect();
    assert_eq!(names, vec!["postgres", "postgres-helper"]);
}

#[tokio::test]
async fn empty_query_needs_no_network_and_icon_rejects_unknown_urls() {
    let dir = tempfile::tempdir().unwrap();
    let service = McpMarketService::new(dir.path().to_path_buf());
    let result = service.search("  ").await;
    assert!(!result.partial);
    assert!(result.servers[0].featured);
    assert!(service.icon("https://evil.example/x.png").await.is_err());
}
