use super::*;

const LOCAL: &str = "127.0.0.1:50000";
const LAN: &str = "192.168.1.20:50000";

fn grant() -> GuestGrant {
    GuestGrant {
        device_id: "dev".into(),
        launch_id: "remote-launch".into(),
        label: "Win PC".into(),
        created_at: "2026-01-01T00:00:00Z".into(),
    }
}

fn input<'a>(path: &'a str, peer: Option<&str>, master: bool, guest: bool) -> AccessInput<'a> {
    AccessInput {
        path,
        is_options: false,
        peer: peer.map(|peer| peer.parse().unwrap()),
        master_ok: master,
        guest: guest.then(grant),
    }
}

const OPEN: RemotePeerPolicy = RemotePeerPolicy {
    guest_only_remote: false,
};
const GUEST_ONLY: RemotePeerPolicy = RemotePeerPolicy {
    guest_only_remote: true,
};

#[test]
fn core_mcp_path_excludes_other_mcp_mounts() {
    assert!(is_core_mcp_path("/mcp"));
    assert!(is_core_mcp_path("/mcp/"));
    assert!(!is_core_mcp_path("/mcp-full"));
    assert!(!is_core_mcp_path("/mcp-hub"));
    assert!(!is_core_mcp_path("/api/sessions"));
}

#[test]
fn loopback_peers_include_v6_and_v4_mapped() {
    assert!(is_loopback_peer("127.0.0.1:1".parse().unwrap()));
    assert!(is_loopback_peer("[::1]:1".parse().unwrap()));
    assert!(is_loopback_peer("[::ffff:127.0.0.1]:1".parse().unwrap()));
    assert!(!is_loopback_peer("[::ffff:10.0.0.1]:1".parse().unwrap()));
    assert!(!is_loopback_peer("100.64.0.2:1".parse().unwrap()));
}

#[test]
fn default_policy_keeps_the_master_token_behaviour() {
    for peer in [Some(LOCAL), Some(LAN), None] {
        assert_eq!(
            decide_access(input("/mcp", peer, true, false), OPEN),
            AccessDecision::Pass
        );
        assert_eq!(
            decide_access(input("/mcp-full", peer, false, false), OPEN),
            AccessDecision::Reject(StatusCode::UNAUTHORIZED, MISSING_TOKEN_MESSAGE)
        );
        // REST：handler 自己鉴权。
        assert_eq!(
            decide_access(input("/api/sessions", peer, false, false), OPEN),
            AccessDecision::Pass
        );
    }
}

#[test]
fn guest_token_is_accepted_only_on_core_mcp() {
    for policy in [OPEN, GUEST_ONLY] {
        for peer in [Some(LOCAL), Some(LAN)] {
            match decide_access(input("/mcp", peer, false, true), policy) {
                AccessDecision::Guest(caller) => {
                    assert_eq!(caller.launch_id, "remote-launch");
                    assert_eq!(caller.label, "Win PC");
                }
                other => panic!("expected guest, got {other:?}"),
            }
            for path in [
                "/mcp-full",
                "/mcp-hub",
                "/api/sessions",
                "/mesh/x",
                "/acp/y",
            ] {
                assert_eq!(
                    decide_access(input(path, peer, false, true), policy),
                    AccessDecision::Reject(StatusCode::FORBIDDEN, GUEST_SCOPE_MESSAGE),
                    "{path}"
                );
            }
        }
    }
}

#[test]
fn guest_only_policy_rejects_remote_master_and_anonymous_requests() {
    for path in [
        "/mcp",
        "/mcp-full",
        "/api/sessions",
        "/api/health",
        "/mesh/x",
    ] {
        for master in [true, false] {
            assert_eq!(
                decide_access(input(path, Some(LAN), master, false), GUEST_ONLY),
                AccessDecision::Reject(StatusCode::FORBIDDEN, REMOTE_PEER_MESSAGE),
                "{path} master={master}"
            );
        }
    }
    // 拿不到来源地址：fail closed。
    assert_eq!(
        decide_access(input("/mcp", None, true, false), GUEST_ONLY),
        AccessDecision::Reject(StatusCode::FORBIDDEN, REMOTE_PEER_MESSAGE)
    );
}

#[test]
fn guest_only_policy_keeps_loopback_master_requests() {
    assert_eq!(
        decide_access(input("/mcp", Some(LOCAL), true, false), GUEST_ONLY),
        AccessDecision::Pass
    );
    assert_eq!(
        decide_access(input("/mcp", Some("[::1]:5"), true, false), GUEST_ONLY),
        AccessDecision::Pass
    );
    assert_eq!(
        decide_access(
            input("/api/sessions", Some(LOCAL), false, false),
            GUEST_ONLY
        ),
        AccessDecision::Pass
    );
}

#[test]
fn remote_guest_wins_over_a_master_token_it_also_carries() {
    assert!(matches!(
        decide_access(input("/mcp", Some(LAN), true, true), GUEST_ONLY),
        AccessDecision::Guest(_)
    ));
    // 本机同时带两枚：按主令牌走（身份照旧取 URL）。
    assert_eq!(
        decide_access(input("/mcp", Some(LOCAL), true, true), GUEST_ONLY),
        AccessDecision::Pass
    );
}

#[test]
fn options_preflight_is_never_judged_here() {
    let mut preflight = input("/mcp", Some(LAN), false, false);
    preflight.is_options = true;
    assert_eq!(decide_access(preflight, GUEST_ONLY), AccessDecision::Pass);
}
