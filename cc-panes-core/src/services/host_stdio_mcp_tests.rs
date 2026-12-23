use super::*;
use serde_json::json;

fn tricky_entry() -> Value {
    json!({
        "type": "stdio",
        "command": r"C:\工具 箱\my server.cmd",
        "args": ["-y", "say \"hi\"", "a&b|c", "%PATH%", "尾\\", "😀", "${HOME}"],
        "env": { "API_KEY": "s3cret \"q\" $x", "名": "值" },
        "timeout": 5
    })
}

#[test]
fn spec_round_trips_as_plain_ascii() {
    let spec = HostStdioSpec::from_entry(&tricky_entry()).unwrap();
    let encoded = spec.encode().unwrap();
    assert!(encoded.is_ascii());
    // guest 里的 Claude 会展开 `${VAR}`：编码后不能再出现 `$`
    assert!(!encoded.contains('$'), "{encoded}");
    assert!(!encoded.contains(['\n', '\r', '\0']));
    assert!(HostStdioSpec::decode(&encoded).unwrap() == spec);
}

#[test]
fn entries_without_a_usable_command_are_rejected() {
    for entry in [
        json!({ "args": ["x"] }),
        json!({ "command": "  " }),
        json!({ "command": "npx", "args": "not-a-list" }),
        json!({ "command": "npx", "env": { "A": 1 } }),
    ] {
        assert!(HostStdioSpec::from_entry(&entry).is_none(), "{entry}");
    }
}

#[test]
fn oversized_spec_and_bad_payload_errors_do_not_echo_content() {
    let spec = HostStdioSpec {
        command: "npx".to_string(),
        args: vec!["top-secret".repeat(4000)],
        env: BTreeMap::new(),
    };
    assert!(!spec.encode().unwrap_err().contains("top-secret"));
    let error = HostStdioSpec::decode(r#"{"command":"x","args":"top-secret"}"#)
        .err()
        .unwrap();
    assert!(!error.contains("top-secret"));
}

#[test]
fn expands_variables_like_claude_does() {
    let lookup = |name: &str| match name {
        "TOKEN" => Some("t0k".to_string()),
        "EMPTY" => Some(String::new()),
        _ => None,
    };
    for (input, expected) in [
        ("Bearer ${TOKEN}", "Bearer t0k"),
        ("${MISSING:-fallback}/${TOKEN}", "fallback/t0k"),
        ("${EMPTY:-unused}", ""),
        ("${MISSING} kept", "${MISSING} kept"),
        ("$TOKEN %TOKEN% ${unclosed", "$TOKEN %TOKEN% ${unclosed"),
        ("值${TOKEN}尾", "值t0k尾"),
    ] {
        assert_eq!(expand_vars(input, &lookup), expected, "{input}");
    }
    let spec = HostStdioSpec {
        command: "${MISSING:-npx}".to_string(),
        args: vec!["${TOKEN}".to_string()],
        env: BTreeMap::from([("K".to_string(), "${TOKEN}".to_string())]),
    }
    .expand(&lookup);
    assert_eq!(spec.command, "npx");
    assert_eq!(spec.args, ["t0k"]);
    assert_eq!(spec.env["K"], "t0k");
}
