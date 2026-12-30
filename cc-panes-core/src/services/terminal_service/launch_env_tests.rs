use super::*;

fn env(pairs: &[(&str, &str)]) -> HashMap<String, String> {
    pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

fn claude_dir(custom: bool, vars: &[(&str, &str)], remove: &[String]) -> Option<PathBuf> {
    let home = cc_cli_adapters::descriptor::descriptor_for("claude")
        .unwrap()
        .home
        .as_ref()
        .unwrap();
    config_dir_at_launch(
        home,
        custom,
        &env(vars),
        remove,
        Some("/proc/config".into()),
        Some("/home/me".into()),
    )
}

#[test]
fn launcher_name_drops_directory_and_extension() {
    assert_eq!(launcher_name("/opt/tools/wrapper"), "wrapper");
    assert_eq!(launcher_name(r"C:\tools\Wrapper.CMD"), "Wrapper");
    assert_eq!(launcher_name("claude"), "claude");
}

#[test]
fn session_env_then_process_env_then_default_dir() {
    let set = [("CLAUDE_CONFIG_DIR", "/acct/config")];
    assert_eq!(claude_dir(false, &set, &[]), Some("/acct/config".into()));
    assert_eq!(claude_dir(false, &[], &[]), Some("/proc/config".into()));
    assert_eq!(
        claude_dir(false, &[], &["CLAUDE_CONFIG_DIR".to_string()]),
        Some(Path::new("/home/me").join(".claude"))
    );
}

#[test]
fn custom_launcher_dir_is_unknown_unless_set_for_the_session() {
    assert_eq!(claude_dir(true, &[], &[]), None);
    let set = [("CLAUDE_CONFIG_DIR", "/acct/config")];
    assert_eq!(claude_dir(true, &set, &[]), Some("/acct/config".into()));
}

#[test]
fn local_env_prefers_the_configured_command() {
    let custom = SessionLaunchEnv::for_local(
        "claude",
        Some("/opt/wrapper"),
        "/opt/wrapper",
        &env(&[]),
        &[],
    )
    .unwrap();
    assert_eq!(custom.launcher, "wrapper");
    assert_eq!(custom.config_dir, None);

    let stock = SessionLaunchEnv::for_local(
        "claude",
        None,
        r"C:\node\node.exe",
        &env(&[("CLAUDE_CONFIG_DIR", "/acct/config")]),
        &[],
    )
    .unwrap();
    assert_eq!(stock.launcher, "claude");
    assert_eq!(stock.config_dir.as_deref(), Some("/acct/config"));
    assert!(SessionLaunchEnv::for_local("none", None, "zsh", &env(&[]), &[]).is_none());
}

#[test]
fn transcript_reveals_the_directory_a_wrapper_really_uses() {
    let mut info =
        SessionLaunchEnv::for_local("claude", Some("/opt/wrapper"), "", &env(&[]), &[]).unwrap();
    info.observe_transcript("/elsewhere/not-a-transcript.txt");
    assert_eq!(info.config_dir, None);

    let config = Path::new("accounts").join("a").join("config");
    let transcript = config.join("projects").join("-repo").join("id.jsonl");
    info.observe_transcript(transcript.to_str().unwrap());
    assert_eq!(info.config_dir.as_deref(), config.to_str());
    assert!(info.config_dir_observed);
}

#[test]
fn transcript_of_a_session_resumed_by_path_says_nothing_about_the_directory() {
    let mut info = SessionLaunchEnv::for_local("claude", Some("/opt/wrapper"), "", &env(&[]), &[])
        .unwrap()
        .with_resumed_by_path(true);
    let transcript = Path::new("other")
        .join("projects")
        .join("-repo")
        .join("id.jsonl");
    info.observe_transcript(transcript.to_str().unwrap());
    assert_eq!(info.config_dir, None);
    assert!(!info.config_dir_observed);
}
