use cc_panes_core::models::settings::WebAccessSettings;

use super::*;

#[test]
fn remote_access_requires_lan_and_auth() {
    let mut settings = WebAccessSettings {
        allow_lan: true,
        auth_enabled: true,
        ..WebAccessSettings::default()
    };
    assert!(!remote_allowed("192.168.1.10".parse().unwrap(), &settings));

    settings.password_salt = Some("00".into());
    settings.password_hash = Some("hash".into());
    assert!(remote_allowed("192.168.1.10".parse().unwrap(), &settings));
}

/// allow_devices 无密码时服务绑 0.0.0.0，但不带设备令牌的局域网请求仍须被拒，
/// 只有设备令牌路径放行。
#[test]
fn allow_devices_without_password_only_admits_device_tokens_from_lan() {
    let settings = WebAccessSettings {
        allow_devices: true,
        ..WebAccessSettings::default()
    };
    let lan: IpAddr = "192.168.1.10".parse().unwrap();
    assert!(!remote_allowed(lan, &settings));
    assert!(device_peer_allowed(lan, &settings, false));
}

#[test]
fn classify_origin_loopback_without_proxy_headers_is_local() {
    let headers = HeaderMap::new();
    assert_eq!(
        classify_origin(Some("127.0.0.1".parse().unwrap()), &headers),
        RequestOrigin::Local
    );
}

#[test]
fn classify_origin_non_loopback_is_remote() {
    let headers = HeaderMap::new();
    assert_eq!(
        classify_origin(Some("192.168.1.10".parse().unwrap()), &headers),
        RequestOrigin::Remote
    );
    // 拿不到源地址按 Remote 保守处理
    assert_eq!(classify_origin(None, &headers), RequestOrigin::Remote);
}

#[test]
fn classify_origin_loopback_with_proxy_headers_is_remote() {
    for header_name in ["x-forwarded-for", "tailscale-user-login"] {
        let mut headers = HeaderMap::new();
        headers.insert(header_name, HeaderValue::from_static("100.64.0.5"));
        assert_eq!(
            classify_origin(Some("127.0.0.1".parse().unwrap()), &headers),
            RequestOrigin::Remote,
            "header {header_name} should mark request as remote"
        );
    }
}

#[test]
fn read_only_denies_only_remote_writes() {
    // 未开只读：全放行
    assert!(!read_only_denies(
        RequestOrigin::Remote,
        false,
        &Method::POST,
        "/api/sessions/x/write"
    ));
    // 本机来源：全放行
    assert!(!read_only_denies(
        RequestOrigin::Local,
        true,
        &Method::DELETE,
        "/api/sessions/x"
    ));
    // 远程 + 只读：GET 放行、写拒绝
    assert!(!read_only_denies(
        RequestOrigin::Remote,
        true,
        &Method::GET,
        "/api/sessions"
    ));
    assert!(read_only_denies(
        RequestOrigin::Remote,
        true,
        &Method::POST,
        "/api/sessions/x/write"
    ));
    assert!(read_only_denies(
        RequestOrigin::Remote,
        true,
        &Method::DELETE,
        "/api/fs/entry"
    ));
    // 查询型 POST 白名单放行
    assert!(!read_only_denies(
        RequestOrigin::Remote,
        true,
        &Method::POST,
        "/api/todos/query"
    ));
    assert!(!read_only_denies(
        RequestOrigin::Remote,
        true,
        &Method::POST,
        "/api/memories/search"
    ));
    assert!(!read_only_denies(
        RequestOrigin::Remote,
        true,
        &Method::POST,
        "/api/terminal/path-link/resolve"
    ));
}

#[test]
fn effective_read_only_quadrants() {
    let base = WebAccessSettings::default();
    let with_password = WebAccessSettings {
        auth_enabled: true,
        password_salt: Some("00".into()),
        password_hash: Some("hash".into()),
        ..WebAccessSettings::default()
    };

    // 只读关闭：任何来源都不只读
    let settings = WebAccessSettings {
        remote_read_only: false,
        remote_authenticated_write: true,
        ..with_password.clone()
    };
    assert!(!effective_read_only(RequestOrigin::Remote, &settings));

    // 只读开启、无例外开关：远程只读，本机全权
    let settings = WebAccessSettings {
        remote_read_only: true,
        ..with_password.clone()
    };
    assert!(effective_read_only(RequestOrigin::Remote, &settings));
    assert!(!effective_read_only(RequestOrigin::Local, &settings));

    // 只读 + 例外开关 + 已配密码：已鉴权远程可写
    let settings = WebAccessSettings {
        remote_read_only: true,
        remote_authenticated_write: true,
        ..with_password
    };
    assert!(!effective_read_only(RequestOrigin::Remote, &settings));

    // 只读 + 例外开关但未配密码：开关不生效（fail-safe）
    let settings = WebAccessSettings {
        remote_read_only: true,
        remote_authenticated_write: true,
        ..base
    };
    assert!(effective_read_only(RequestOrigin::Remote, &settings));
}

#[test]
fn whitelist_limits_remote_ips() {
    let settings = WebAccessSettings {
        allow_lan: true,
        auth_enabled: true,
        password_salt: Some("00".into()),
        password_hash: Some("hash".into()),
        ip_whitelist: vec!["192.168.1.20".into()],
        ..WebAccessSettings::default()
    };

    assert!(!remote_allowed("192.168.1.10".parse().unwrap(), &settings));
    assert!(remote_allowed("192.168.1.20".parse().unwrap(), &settings));
}
