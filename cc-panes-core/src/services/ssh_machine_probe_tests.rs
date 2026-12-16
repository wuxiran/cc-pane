use super::*;
use crate::models::ssh_machine::AuthMethod;

fn machine(host: &str) -> SshMachine {
    SshMachine {
        id: "m".into(),
        name: "m".into(),
        host: host.into(),
        port: 22,
        user: None,
        auth_method: AuthMethod::Key,
        identity_file: None,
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
fn uname_maps_darwin_to_macos() {
    assert_eq!(normalize_uname("Darwin\n"), "macos");
    assert_eq!(normalize_uname("Linux\n"), "linux");
}

#[test]
fn windows_ver_output_is_recognized() {
    assert!(is_windows_ver_output(
        "\r\nMicrosoft Windows [Version 10.0.26100.4349]\r\n"
    ));
    assert!(!is_windows_ver_output("ver: command not found"));
}

#[test]
fn loopback_and_routed_hosts_are_not_http_probed() {
    assert_eq!(http_probe_host(&machine("127.0.0.1")), None);
    assert_eq!(http_probe_host(&machine("localhost")), None);
    assert_eq!(
        http_probe_host(&machine("192.168.2.9")).as_deref(),
        Some("192.168.2.9")
    );
    assert_eq!(
        http_probe_host(&machine("fe80::1")).as_deref(),
        Some("[fe80::1]")
    );
}

#[test]
fn auth_status_and_health_shapes() {
    assert!(looks_like_cc_panes_auth_status(
        &serde_json::json!({"authRequired": true, "authenticated": false})
    ));
    assert!(!looks_like_cc_panes_auth_status(
        &serde_json::json!({"ok": true})
    ));
    assert!(health_supports_pairing(&serde_json::json!({"ok": true})));
    assert!(!health_supports_pairing(
        &serde_json::json!({"status": "up"})
    ));
}
