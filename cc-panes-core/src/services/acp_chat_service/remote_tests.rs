use super::*;

fn machine(auth: AuthMethod) -> SshMachine {
    SshMachine {
        id: "m1".into(),
        name: "box".into(),
        host: "192.168.2.9".into(),
        port: 2222,
        user: Some("a".into()),
        auth_method: auth,
        identity_file: Some("/keys/id_rsa".into()),
        description: None,
        default_path: None,
        tags: vec![],
        proxy: None,
        jump_host: None,
        has_stored_password: false,
        has_stored_proxy_password: false,
        created_at: String::new(),
        updated_at: String::new(),
    }
}

#[test]
fn ssh_args_carry_port_identity_and_user() {
    let target = remote_target(&machine(AuthMethod::Key), Some("linux")).unwrap();
    assert!(!target.windows);
    let tail: Vec<&str> = target
        .ssh_args
        .iter()
        .rev()
        .take(4)
        .rev()
        .map(String::as_str)
        .collect();
    assert_eq!(tail, ["2222", "-i", "/keys/id_rsa", "a@192.168.2.9"]);
    assert!(target.ssh_args.contains(&"BatchMode=yes".to_string()));
}

#[test]
fn password_and_routed_machines_are_rejected() {
    assert!(remote_target(&machine(AuthMethod::Password), None).is_err());
}

#[test]
fn posix_scripts_quote_and_expand_home() {
    let target = remote_target(&machine(AuthMethod::Key), Some("linux")).unwrap();
    assert_eq!(
        cwd_probe_script(&target, "~"),
        r#"exec "${SHELL:-/bin/sh}" -lc 'cd "$HOME" && pwd'"#
    );
    assert_eq!(
        cwd_probe_script(&target, "~/my dir"),
        r#"exec "${SHELL:-/bin/sh}" -lc 'cd "$HOME"/'\''my dir'\'' && pwd'"#
    );
    let launch = launch_script(
        &target,
        "/home/a/it's",
        "npx",
        &["-y".into(), "pi-acp@0.0.33".into()],
    );
    assert_eq!(
        launch,
        r#"exec "${SHELL:-/bin/sh}" -lc 'cd '\''/home/a/it'\''\'\'''\''s'\'' && exec '\''npx'\'' '\''-y'\'' '\''pi-acp@0.0.33'\'''"#
    );
}

#[test]
fn windows_scripts_use_cmd() {
    let target = remote_target(&machine(AuthMethod::Key), Some("Windows")).unwrap();
    assert!(target.windows);
    assert_eq!(
        cwd_probe_script(&target, "~"),
        r#"cmd /d /s /c "cd /d %USERPROFILE% && cd""#
    );
    assert_eq!(
        launch_script(&target, r"C:\Users\a\my work", "claude-code-acp", &[]),
        r#"cmd /d /s /c "cd /d "C:\Users\a\my work" && claude-code-acp""#
    );
}
