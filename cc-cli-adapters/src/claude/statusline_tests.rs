use super::*;
use serde_json::json;
use tempfile::tempdir;

#[test]
fn without_a_user_statusline_only_ours_is_set() {
    let injection = wrap_statusline("hook statusline".to_string(), None);

    assert_eq!(
        injection.status_line,
        json!({ "type": "command", "command": "hook statusline" })
    );
    assert_eq!(injection.chain, None);
}

#[test]
fn the_user_statusline_is_chained_and_its_other_fields_kept() {
    let user = json!({ "type": "command", "command": "~/.claude/line.sh", "padding": 2 });

    let injection = wrap_statusline("hook statusline".to_string(), Some(user));

    assert_eq!(injection.chain.as_deref(), Some("~/.claude/line.sh"));
    assert_eq!(injection.status_line["padding"], 2);
    assert_eq!(injection.status_line["command"], "hook statusline");
}

#[test]
fn an_existing_ccpanes_statusline_is_not_chained_into_itself() {
    let user = json!({ "type": "command", "command": "'/x/cc-panes-cli-hook' statusline" });

    assert_eq!(wrap_statusline("new".to_string(), Some(user)).chain, None);
}

#[test]
fn the_most_specific_settings_file_wins() {
    let dir = tempdir().unwrap();
    let write = |name: &str, command: &str| {
        let path = dir.path().join(name);
        std::fs::write(
            &path,
            json!({ "statusLine": { "command": command } }).to_string(),
        )
        .unwrap();
        path
    };
    let user = write("user.json", "user");
    let project = write("project.json", "project");
    let missing = dir.path().join("local.json");

    let found = effective_user_statusline(&[user.clone(), project, missing]).unwrap();
    assert_eq!(found["command"], "project");
    assert_eq!(
        effective_user_statusline(&[user]).unwrap()["command"],
        "user"
    );
}

#[test]
fn applying_keeps_existing_env_and_adds_the_chain() {
    let mut settings = serde_json::Map::new();
    settings.insert("env".to_string(), json!({ "A": "1" }));

    StatuslineInjection {
        status_line: json!({ "type": "command", "command": "hook" }),
        chain: Some("mine".to_string()),
    }
    .apply(&mut settings);

    assert_eq!(settings["env"]["A"], "1");
    assert_eq!(settings["env"][STATUSLINE_CHAIN_ENV], "mine");
    assert_eq!(settings["statusLine"]["command"], "hook");
}
