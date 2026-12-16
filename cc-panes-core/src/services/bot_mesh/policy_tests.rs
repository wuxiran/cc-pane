use super::*;
use serde_json::json;

fn request(kind: &str) -> Value {
    json!({
        "toolCall": {"toolCallId": "t1", "kind": kind, "title": "x"},
        "options": [
            {"optionId": "allow", "kind": "allow_once"},
            {"optionId": "always", "kind": "allow_always"},
            {"optionId": "no", "kind": "reject_once"},
        ],
    })
}

#[test]
fn serde_uses_snake_case_and_defaults_to_ask_origin() {
    assert_eq!(
        serde_json::to_value(RemotePolicy::AskOrigin).unwrap(),
        "ask_origin"
    );
    let parsed: RemotePolicy = serde_json::from_value(json!("full")).unwrap();
    assert_eq!(parsed, RemotePolicy::Full);
    assert_eq!(RemotePolicy::default(), RemotePolicy::AskOrigin);
    assert!(serde_json::from_value::<RemotePolicy>(json!("root")).is_err());
}

#[test]
fn full_requires_a_paired_device() {
    assert_eq!(
        effective_policy(RemotePolicy::Full, true),
        RemotePolicy::Full
    );
    assert_eq!(
        effective_policy(RemotePolicy::Full, false),
        RemotePolicy::AskOrigin
    );
    assert_eq!(
        effective_policy(RemotePolicy::Deny, false),
        RemotePolicy::Deny
    );
}

#[test]
fn auto_approve_sets_per_level() {
    let allow = vec!["read".to_string(), "*".to_string(), " ".to_string()];
    assert!(remote_auto_approve_kinds(RemotePolicy::Deny, &allow).is_empty());
    assert!(remote_auto_approve_kinds(RemotePolicy::AskOrigin, &allow).is_empty());
    assert_eq!(
        remote_auto_approve_kinds(RemotePolicy::Allowlist, &allow),
        vec!["read"]
    );
    assert_eq!(
        remote_auto_approve_kinds(RemotePolicy::Full, &[]),
        vec!["*"]
    );
}

fn relay(
    origin: &str,
    policy: Option<RemotePolicy>,
    kinds: &[&str],
) -> super::super::records::MeshRelay {
    super::super::records::MeshRelay {
        origin: origin.into(),
        policy,
        allow_kinds: kinds.iter().map(|k| k.to_string()).collect(),
    }
}

#[test]
fn resolve_takes_the_strictest_policy_along_the_chain() {
    let kinds = vec!["read".to_string(), "edit".to_string()];
    // 纯本机：不套远程策略。
    assert_eq!(resolve(RemotePolicy::Full, &kinds, "bot:a", None), None);
    assert_eq!(resolve(RemotePolicy::Full, &kinds, "desktop", None), None);
    // 本机 Bot A 在服务手机消息时转给本机 Bot B：B 的回合按手机来源算（full 降级）。
    let phone = relay("mobile", Some(RemotePolicy::AskOrigin), &[]);
    assert_eq!(
        resolve(RemotePolicy::Full, &kinds, "bot:a", Some(&phone))
            .unwrap()
            .policy,
        RemotePolicy::AskOrigin
    );
    // 链路上游是 deny：下游 full 也只能 deny。
    let denied = relay("device:Mac", Some(RemotePolicy::Deny), &[]);
    assert_eq!(
        resolve(RemotePolicy::Full, &kinds, "device:Peer", Some(&denied))
            .unwrap()
            .policy,
        RemotePolicy::Deny
    );
    // allowlist 与 allowlist：放行集合取交集。
    let narrow = relay(
        "device:Mac",
        Some(RemotePolicy::Allowlist),
        &["read", "fetch"],
    );
    let cap = resolve(
        RemotePolicy::Allowlist,
        &kinds,
        "device:Peer",
        Some(&narrow),
    )
    .unwrap();
    assert_eq!(cap.policy, RemotePolicy::Allowlist);
    assert_eq!(cap.allow_kinds, vec!["read".to_string()]);
    // 发送方声称更宽（full）不会放宽本机策略。
    let loose = relay("device:Mac", Some(RemotePolicy::Full), &[]);
    assert_eq!(
        resolve(RemotePolicy::AskOrigin, &kinds, "device:Peer", Some(&loose))
            .unwrap()
            .policy,
        RemotePolicy::AskOrigin
    );
}

#[test]
fn bypass_settings_are_detected() {
    assert!(settings_bypass_permissions(
        &json!({"permissions": {"defaultMode": "bypassPermissions"}})
    ));
    assert!(!settings_bypass_permissions(
        &json!({"permissions": {"defaultMode": "default"}})
    ));
    assert!(!settings_bypass_permissions(&json!({})));
    assert_eq!(unenforceable_reason("grok"), Some("grok"));
    assert_eq!(unenforceable_reason("codex"), None);
}

#[test]
fn decide_per_level() {
    let allow = vec!["read".to_string()];
    assert_eq!(
        decide(RemotePolicy::Deny, &allow, &request("read")),
        PolicyAction::Reject(Some("no".into()))
    );
    assert_eq!(
        decide(RemotePolicy::Deny, &allow, &json!({"options": []})),
        PolicyAction::Reject(None)
    );
    assert_eq!(
        decide(RemotePolicy::AskOrigin, &allow, &request("read")),
        PolicyAction::Ask
    );
    assert_eq!(
        decide(RemotePolicy::Allowlist, &allow, &request("read")),
        PolicyAction::Approve("allow".into())
    );
    assert_eq!(
        decide(RemotePolicy::Allowlist, &allow, &request("execute")),
        PolicyAction::Ask
    );
    assert_eq!(
        decide(RemotePolicy::Full, &[], &request("execute")),
        PolicyAction::Approve("allow".into())
    );
}
