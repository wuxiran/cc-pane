use super::*;
use cc_panes_core::models::ssh_machine::AuthMethod;

fn machine(port: u16, user: Option<&str>, default_path: Option<&str>) -> SshMachine {
    SshMachine {
        id: "m1".into(),
        name: "box".into(),
        host: "192.168.2.9".into(),
        port,
        user: user.map(str::to_string),
        auth_method: AuthMethod::Key,
        identity_file: Some("~/.ssh/id_rsa".into()),
        description: None,
        default_path: default_path.map(str::to_string),
        tags: vec!["gpu".into()],
        proxy: None,
        jump_host: None,
        has_stored_password: true,
        has_stored_proxy_password: false,
        created_at: String::new(),
        updated_at: String::new(),
    }
}

#[test]
fn terminal_target_matches_frontend_path_shape() {
    let (path, info) = machine_terminal_target(&machine(22, Some("a"), None), "~");
    assert_eq!(path, "ssh://a@192.168.2.9/~");
    assert_eq!(info.machine_id.as_deref(), Some("m1"));
    let (path, _) = machine_terminal_target(&machine(2222, None, None), "/srv");
    assert_eq!(path, "ssh://192.168.2.9:2222//srv");
}

#[test]
fn runtime_prefers_cwd_then_default_path_then_home() {
    let m = machine(22, Some("a"), Some("~/work"));
    let (_, rt) = machine_runtime(&m, Some("/opt"));
    assert_eq!(rt.ssh.unwrap().remote_path, "/opt");
    let (_, rt) = machine_runtime(&m, None);
    assert_eq!(rt.ssh.unwrap().remote_path, "~/work");
    let (_, rt) = machine_runtime(&machine(22, None, None), Some("  "));
    assert_eq!(rt.ssh.unwrap().remote_path, "~");
    assert_eq!(rt.kind, LaunchRuntimeKind::Ssh);
}

#[test]
fn summary_has_no_credentials() {
    let json = ssh_machine_summary(&machine(22, Some("a"), None)).to_string();
    assert!(!json.contains("hasStoredPassword"));
    assert!(!json.contains("password"));
}
