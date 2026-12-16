use super::*;
use crate::models::provider::{ProviderEndpoints, ProviderOrigin, ProviderType};
use std::cell::Cell;

fn relay_provider(kind: ProviderOriginKind, external_id: &str, url: &str) -> Provider {
    Provider {
        id: "p".into(),
        provider_type: ProviderType::Anthropic,
        endpoints: ProviderEndpoints {
            anthropic: Some(url.into()),
            ..ProviderEndpoints::default()
        },
        source: Some(ProviderOrigin {
            kind,
            external_id: Some(external_id.into()),
            imported_at: None,
            fingerprint: None,
        }),
        ..Provider::default()
    }
}

#[test]
fn loopback_detection_covers_ipv4_ipv6_and_localhost() {
    assert_eq!(
        loopback_host_port("http://127.0.0.1:3425/v1"),
        Some(("127.0.0.1".into(), 3425))
    );
    assert_eq!(
        loopback_host_port("http://localhost:15721"),
        Some(("localhost".into(), 15721))
    );
    assert_eq!(
        loopback_host_port("http://[::1]:3425"),
        Some(("::1".into(), 3425))
    );
    assert_eq!(
        loopback_host_port("http://127.0.0.1"),
        Some(("127.0.0.1".into(), 80))
    );
    assert_eq!(loopback_host_port("https://relay.example.com"), None);
    assert_eq!(loopback_host_port("http://192.168.1.20:3425/v1"), None);
    assert_eq!(loopback_host_port("not a url"), None);
}

#[test]
fn decision_probes_only_gateway_sources_on_loopback_in_local_runtime() {
    let magpie = relay_provider(
        ProviderOriginKind::Magpie,
        "group:code",
        "http://127.0.0.1:3425",
    );
    assert_eq!(
        relay_probe_decision(Some(&magpie), LaunchRuntime::Local),
        RelayProbeDecision::Probe {
            gateway: RelayGateway::Magpie,
            host: "127.0.0.1".into(),
            port: 3425
        }
    );
    for runtime in [LaunchRuntime::Wsl, LaunchRuntime::Ssh] {
        assert_eq!(
            relay_probe_decision(Some(&magpie), runtime),
            RelayProbeDecision::SkipRemoteRuntime {
                gateway: RelayGateway::Magpie
            }
        );
    }
    // Magpie 的普通中转站（非路由组）不探
    let plain = relay_provider(ProviderOriginKind::Magpie, "myrelay", "http://127.0.0.1:1");
    assert_eq!(
        relay_probe_decision(Some(&plain), LaunchRuntime::Local),
        RelayProbeDecision::NotApplicable
    );
    // 指向局域网的路由组（共享的 Magpie）不探
    let remote = relay_provider(
        ProviderOriginKind::Magpie,
        "group:code",
        "http://192.168.1.20:3425",
    );
    assert_eq!(
        relay_probe_decision(Some(&remote), LaunchRuntime::Local),
        RelayProbeDecision::NotApplicable
    );
    // 手动建的回环中转站不探
    let mut manual = magpie.clone();
    manual.source = None;
    assert_eq!(
        relay_probe_decision(Some(&manual), LaunchRuntime::Local),
        RelayProbeDecision::NotApplicable
    );
    assert_eq!(
        relay_probe_decision(None, LaunchRuntime::Local),
        RelayProbeDecision::NotApplicable
    );
    let proxy = relay_provider(
        ProviderOriginKind::CcSwitch,
        "proxy:claude",
        "http://127.0.0.1:15721",
    );
    assert!(matches!(
        relay_probe_decision(Some(&proxy), LaunchRuntime::Local),
        RelayProbeDecision::Probe {
            gateway: RelayGateway::CcSwitchProxy,
            port: 15721,
            ..
        }
    ));
}

#[test]
fn unreachable_gateway_fails_with_coded_user_visible_error() {
    let magpie = relay_provider(
        ProviderOriginKind::Magpie,
        "group:code",
        "http://127.0.0.1:3425",
    );
    let err =
        check_relay_gateway_with(Some(&magpie), LaunchRuntime::Local, |_, _| false).unwrap_err();
    let text = err.to_string();
    assert!(
        text.contains("Magpie 网关未运行（127.0.0.1:3425）"),
        "{text}"
    );
    assert!(text.contains("magpie serve"), "{text}");
    let value = serde_json::to_value(&err).unwrap();
    assert_eq!(value["code"], "MAGPIE_GATEWAY_UNREACHABLE");
    assert_eq!(value["params"]["address"], "127.0.0.1:3425");

    let proxy = relay_provider(
        ProviderOriginKind::CcSwitch,
        "proxy:codex",
        "http://127.0.0.1:15721/v1",
    );
    let err =
        check_relay_gateway_with(Some(&proxy), LaunchRuntime::Local, |_, _| false).unwrap_err();
    assert_eq!(
        serde_json::to_value(&err).unwrap()["code"],
        "CC_SWITCH_PROXY_UNREACHABLE"
    );

    assert!(check_relay_gateway_with(Some(&magpie), LaunchRuntime::Local, |_, _| true).is_ok());
    // 远端会话：不调用探测
    let called = Cell::new(false);
    assert!(
        check_relay_gateway_with(Some(&magpie), LaunchRuntime::Wsl, |_, _| {
            called.set(true);
            false
        })
        .is_ok()
    );
    assert!(!called.get());
}

#[test]
fn tcp_probe_hits_own_ephemeral_listener_and_misses_after_close() {
    // 关掉后的临时端口可能被并行测试立刻复用（网关测试也在绑临时端口）：换端口重试几次，
    // 只要有一次观察到「关了就连不上」即可，避免 CI 偶发失败。
    let missed_after_close = (0..5).any(|_| {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        assert!(tcp_reachable("127.0.0.1", port, RELAY_PROBE_TIMEOUT));
        drop(listener);
        !tcp_reachable("127.0.0.1", port, RELAY_PROBE_TIMEOUT)
    });
    assert!(missed_after_close);
}
