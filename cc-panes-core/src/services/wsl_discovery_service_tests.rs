use super::inner::{
    check_already_imported, decode_utf16le, default_distro_from_registry, normalize_distro_name,
    parse_wsl_list, resolve_default_distro_via_wsl_list,
};
use crate::models::ssh_machine::SshMachine;
use crate::models::wsl::WslDistroState;

#[test]
fn parses_wsl_list_output() {
    let text = "  NAME                   STATE           VERSION\n\
                         * Ubuntu                 Running         2\n\
                           Debian                 Stopped         2\n\
                           kali-linux             Stopped         1\n";

    let result = parse_wsl_list(text);
    assert_eq!(result.len(), 3);
    assert_eq!(result[0].0, "Ubuntu");
    assert_eq!(result[0].1, WslDistroState::Running);
    assert_eq!(result[0].2, 2);
    assert!(result[0].3);
    assert_eq!(result[1].0, "Debian");
    assert_eq!(result[1].1, WslDistroState::Stopped);
    assert!(!result[1].3);
    assert_eq!(result[2].0, "kali-linux");
    assert_eq!(result[2].2, 1);
}

#[test]
fn parses_empty_output() {
    let result = parse_wsl_list("");
    assert!(result.is_empty());
}

#[test]
fn check_imported_matches_localhost_with_name() {
    let machines = vec![SshMachine {
        id: "1".into(),
        name: "WSL: Ubuntu".into(),
        host: "localhost".into(),
        port: 22,
        user: Some("user".into()),
        auth_method: Default::default(),
        identity_file: None,
        description: None,
        default_path: None,
        tags: vec![],
        has_stored_password: false,
        proxy: None,
        jump_host: None,
        has_stored_proxy_password: false,
        created_at: String::new(),
        updated_at: String::new(),
    }];

    assert!(check_already_imported("Ubuntu", &machines));
    assert!(!check_already_imported("Debian", &machines));
}

#[test]
fn check_imported_matches_wsl_tag() {
    let machines = vec![SshMachine {
        id: "2".into(),
        name: "My Linux".into(),
        host: "localhost".into(),
        port: 22,
        user: None,
        auth_method: Default::default(),
        identity_file: None,
        description: None,
        default_path: None,
        tags: vec!["wsl".into()],
        has_stored_password: false,
        proxy: None,
        jump_host: None,
        has_stored_proxy_password: false,
        created_at: String::new(),
        updated_at: String::new(),
    }];

    assert!(check_already_imported("Debian", &machines));
}

#[test]
fn check_imported_non_localhost_ignored() {
    let machines = vec![SshMachine {
        id: "3".into(),
        name: "WSL: Ubuntu".into(),
        host: "remote-server".into(),
        port: 22,
        user: None,
        auth_method: Default::default(),
        identity_file: None,
        description: None,
        default_path: None,
        tags: vec!["wsl".into()],
        has_stored_password: false,
        proxy: None,
        jump_host: None,
        has_stored_proxy_password: false,
        created_at: String::new(),
        updated_at: String::new(),
    }];

    assert!(!check_already_imported("Ubuntu", &machines));
}

#[test]
fn decode_utf16le_works() {
    let bytes: Vec<u8> = vec![0x48, 0x00, 0x69, 0x00];
    assert_eq!(decode_utf16le(&bytes), "Hi");
}

#[test]
fn decode_utf16le_with_bom() {
    let bytes: Vec<u8> = vec![0xFF, 0xFE, 0x48, 0x00, 0x69, 0x00];
    assert_eq!(decode_utf16le(&bytes), "Hi");
}

#[test]
fn registry_distro_name_is_trimmed_and_empty_is_none() {
    assert_eq!(
        normalize_distro_name("Ubuntu-24.04\0"),
        Some("Ubuntu-24.04".to_string())
    );
    assert_eq!(
        normalize_distro_name("  Debian \0\0"),
        Some("Debian".to_string())
    );
    assert_eq!(normalize_distro_name("\0"), None);
    assert_eq!(normalize_distro_name(""), None);
}

/// 本机真读一次注册表：`wsl --list` 标了 `*` 的机器上，注册表**必须**读到同名
/// （WSL 有默认发行版时一定写了 Lxss\DefaultDistribution）。没装 WSL 的机器
/// 列表为 None 则跳过。这条测试把「注册表路径写错 → 永远走回退」暴露出来。
#[test]
fn registry_default_distro_agrees_with_wsl_list_when_available() {
    let Ok(Some(from_list)) = resolve_default_distro_via_wsl_list() else {
        return;
    };
    assert_eq!(
        default_distro_from_registry().as_deref(),
        Some(from_list.as_str())
    );
}
