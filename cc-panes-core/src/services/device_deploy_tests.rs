use super::*;

fn platform() -> RemotePlatform {
    RemotePlatform {
        os: "linux".into(),
        arch: "x86_64".into(),
        home: "/home/dev".into(),
        user: "dev".into(),
        login_path: Some("/home/dev/.nvm/versions/node/v20/bin:/usr/bin".into()),
        has_systemd_user: true,
        linger: Some(false),
        installed_version: None,
    }
}

#[test]
fn unit_runs_headless_on_loopback_with_login_path() {
    let unit = systemd_unit(&platform(), 18765);
    assert!(unit.contains("ExecStart='/home/dev/.cc-panes/bin/cc-panes-web' --headless --port 18765 --cwd '/home/dev'"));
    assert!(unit.contains("Environment=\"PATH=/home/dev/.nvm/versions/node/v20/bin:/usr/bin\""));
    assert!(!unit.contains("--host"));
}

#[test]
fn normalizes_uname() {
    assert_eq!(normalize_os("Darwin\n"), "macos");
    assert_eq!(normalize_os("Linux"), "linux");
    assert_eq!(normalize_arch("arm64"), "aarch64");
    assert_eq!(normalize_arch("amd64"), "x86_64");
    assert_eq!(platform().asset_suffix(), "linux-x86_64");
}

#[test]
fn quotes_single_quotes() {
    assert_eq!(posix_quote("it's"), "'it'\\''s'");
}
