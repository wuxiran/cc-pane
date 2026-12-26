use super::*;

fn env(pairs: &[(&str, &str)]) -> HashMap<String, String> {
    pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

#[test]
fn session_env_wins_over_process_env() {
    let dir = target_claude_config_dir(
        &env(&[("CLAUDE_CONFIG_DIR", "/acct/config")]),
        &[],
        Some("/proc/config".into()),
        Some("/home/me".into()),
    );
    assert_eq!(dir, Some(PathBuf::from("/acct/config")));
}

#[test]
fn process_env_used_when_session_env_absent() {
    let dir = target_claude_config_dir(
        &env(&[]),
        &[],
        Some("/proc/config".into()),
        Some("/home/me".into()),
    );
    assert_eq!(dir, Some(PathBuf::from("/proc/config")));
}

#[test]
fn removed_env_falls_back_to_default_dir() {
    let dir = target_claude_config_dir(
        &env(&[]),
        &["CLAUDE_CONFIG_DIR".to_string()],
        Some("/proc/config".into()),
        Some("/home/me".into()),
    );
    assert_eq!(dir, Some(PathBuf::from("/home/me/.claude")));
}

#[test]
fn blank_values_count_as_unset() {
    let dir = target_claude_config_dir(
        &env(&[("CLAUDE_CONFIG_DIR", "  ")]),
        &[],
        Some(String::new()),
        Some("/home/me".into()),
    );
    assert_eq!(dir, Some(PathBuf::from("/home/me/.claude")));
}
