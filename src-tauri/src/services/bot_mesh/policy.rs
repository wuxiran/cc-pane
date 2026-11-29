//! 按 Bot 的远程权限策略（docs/112 §5.3）。
//!
//! 只作用于「由远程消息开启的回合」：本机桌面 / IM 发起的回合仍按 Bot 自己的
//! `autoApproveKinds`。远程回合把 [`remote_auto_approve_kinds`] 挂在**被接纳的那
//! 一回合**上（`Admission`），随回合结束失效，会话级设置不动；漏到审批卡上的请求
//! 再由 [`decide`] 兜底（deny 自动拒绝、full 自动放行、其余留给发起方 / 本机主人）。
//!
//! 链路最严：Bot A 在服务远程消息时再转给 Bot B（本机或其他电脑），B 的回合取
//! 「B 自己对该来源的策略」与「A 那条链路的策略」中更严的一档（[`resolve`]）。
//!
//! 不弹权限请求的引擎（Grok ACP、Claude 在 `bypassPermissions` 环境下）根本
//! 不经过审批，非 `full` 的远程回合在它们上无法执行策略：[`unenforceable_reason`]
//! 判定后投递直接拒绝，界面在策略对话框里明示。

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::services::acp_chat_service::{pick_auto_approve_option, AUTO_APPROVE_ALL};

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum RemotePolicy {
    /// 远程回合里的一切工具调用自动拒绝（可以聊天，不能动手）。
    Deny,
    /// 审批回传发起方（手机 / 发起设备），本机桌面也可代批。
    #[default]
    AskOrigin,
    /// 命中 `remoteAllowKinds` 自动放行，其余同 ask_origin。
    Allowlist,
    /// 最高权限：远程回合全部自动放行（与 Automations headless 同一通道）。
    Full,
}

impl RemotePolicy {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Deny => "deny",
            Self::AskOrigin => "ask_origin",
            Self::Allowlist => "allowlist",
            Self::Full => "full",
        }
    }
}

/// `full` 只对已配对设备（设备令牌）生效；Cookie 会话 / 未知来源降级为 ask_origin。
pub fn effective_policy(policy: RemotePolicy, paired_device: bool) -> RemotePolicy {
    if policy == RemotePolicy::Full && !paired_device {
        RemotePolicy::AskOrigin
    } else {
        policy
    }
}

impl RemotePolicy {
    /// 越大越严。
    pub fn strictness(self) -> u8 {
        match self {
            Self::Full => 0,
            Self::Allowlist => 1,
            Self::AskOrigin => 2,
            Self::Deny => 3,
        }
    }
}

/// 一档策略 + 它的 allowlist（只对 `allowlist` 有意义）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PolicyCap {
    pub policy: RemotePolicy,
    pub allow_kinds: Vec<String>,
}

impl PolicyCap {
    pub fn new(policy: RemotePolicy, allow_kinds: &[String]) -> Self {
        Self {
            policy,
            allow_kinds: allow_kinds.to_vec(),
        }
    }

    /// 两档取更严；都是 allowlist 时放行集合取交集。
    pub fn stricter(self, other: Self) -> Self {
        use std::cmp::Ordering;
        match self.policy.strictness().cmp(&other.policy.strictness()) {
            Ordering::Greater => self,
            Ordering::Less => other,
            Ordering::Equal if self.policy == RemotePolicy::Allowlist => Self {
                policy: RemotePolicy::Allowlist,
                allow_kinds: self
                    .allow_kinds
                    .into_iter()
                    .filter(|kind| other.allow_kinds.contains(kind))
                    .collect(),
            },
            Ordering::Equal => self,
        }
    }
}

/// 一次投递实际生效的策略。`origin` 是本跳的权威来源；`relay` 是链路上游的原始
/// 来源与策略（本机接力时由本机填，跨电脑时由已配对的发送方填——它只能让结果
/// 更严，所以发送方声称什么都不会放宽）。None = 纯本机回合，不套远程策略。
pub fn resolve(
    bot_policy: RemotePolicy,
    bot_allow_kinds: &[String],
    origin: &str,
    relay: Option<&super::records::MeshRelay>,
) -> Option<PolicyCap> {
    use super::deliver::is_remote_origin;
    let own = |origin: &str| {
        is_remote_origin(origin).then(|| {
            PolicyCap::new(
                effective_policy(bot_policy, origin.starts_with("device:")),
                bot_allow_kinds,
            )
        })
    };
    let mut caps = vec![own(origin)];
    if let Some(relay) = relay {
        caps.push(own(&relay.origin));
        caps.push(
            relay
                .policy
                .map(|policy| PolicyCap::new(policy, &relay.allow_kinds)),
        );
    }
    caps.into_iter().flatten().reduce(PolicyCap::stricter)
}

/// 这个引擎能不能在远程回合里执行非 `full` 的策略。Some(原因码) = 不能：
/// - `grok`：Grok 的 ACP 模式从不发权限请求（docs/94 §6.1）；
/// - `claudeBypass`：Claude 的 `settings.json` 里 `defaultMode: bypassPermissions`，
///   ACP `set_mode` 压不过它，工具调用不会经过审批。
pub fn unenforceable_reason(engine_id: &str) -> Option<&'static str> {
    match engine_id.trim() {
        "grok" => Some("grok"),
        "claude" if claude_bypasses_permissions() => Some("claudeBypass"),
        _ => None,
    }
}

fn claude_bypasses_permissions() -> bool {
    let dir = std::env::var_os("CLAUDE_CONFIG_DIR")
        .map(std::path::PathBuf::from)
        .or_else(|| dirs::home_dir().map(|home| home.join(".claude")));
    dir.and_then(|dir| std::fs::read_to_string(dir.join("settings.json")).ok())
        .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
        .is_some_and(|settings| settings_bypass_permissions(&settings))
}

/// Claude `settings.json` 是否默认跳过权限确认。
pub fn settings_bypass_permissions(settings: &Value) -> bool {
    settings
        .pointer("/permissions/defaultMode")
        .and_then(Value::as_str)
        == Some("bypassPermissions")
}

/// 远程回合期间会话的自动放行集合。
pub fn remote_auto_approve_kinds(policy: RemotePolicy, allow_kinds: &[String]) -> Vec<String> {
    match policy {
        RemotePolicy::Deny | RemotePolicy::AskOrigin => Vec::new(),
        RemotePolicy::Allowlist => allow_kinds
            .iter()
            .map(|kind| kind.trim().to_string())
            // allowlist 不接受通配：要全放行请明确选 full。
            .filter(|kind| !kind.is_empty() && kind != AUTO_APPROVE_ALL)
            .collect(),
        RemotePolicy::Full => vec![AUTO_APPROVE_ALL.to_string()],
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PolicyAction {
    /// 选这个 optionId 放行。
    Approve(String),
    /// 拒绝：有 reject 选项就选它，否则 None = 取消。
    Reject(Option<String>),
    /// 留着等人（发起方或本机主人）。
    Ask,
}

fn options_of(params: &Value) -> &[Value] {
    params
        .get("options")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
}

fn reject_option(options: &[Value]) -> Option<String> {
    let kind_of = |option: &Value| {
        option
            .get("kind")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string()
    };
    options
        .iter()
        .find(|option| kind_of(option) == "reject_once")
        .or_else(|| {
            options
                .iter()
                .find(|option| kind_of(option).starts_with("reject"))
        })
        .and_then(|option| option.get("optionId"))
        .and_then(Value::as_str)
        .map(str::to_string)
}

/// `permission_request` 的 `params.toolCall.kind`（两类会话都归一成这个形状）。
pub fn tool_kind(params: &Value) -> Option<&str> {
    params
        .get("toolCall")
        .and_then(|call| call.get("kind"))
        .and_then(Value::as_str)
        .filter(|kind| !kind.is_empty())
}

/// 远程回合里漏到审批卡上的请求怎么处理。
pub fn decide(policy: RemotePolicy, allow_kinds: &[String], params: &Value) -> PolicyAction {
    let options = options_of(params);
    match policy {
        RemotePolicy::Deny => PolicyAction::Reject(reject_option(options)),
        RemotePolicy::AskOrigin => PolicyAction::Ask,
        RemotePolicy::Allowlist => {
            let kinds = remote_auto_approve_kinds(policy, allow_kinds);
            if crate::services::acp_chat_service::auto_approves(&kinds, tool_kind(params)) {
                match pick_auto_approve_option(options, false)
                    .and_then(|id| id.as_str().map(str::to_string))
                {
                    Some(option) => PolicyAction::Approve(option),
                    // 多个 allow 并列（让用户选）→ 不替人乱答。
                    None => PolicyAction::Ask,
                }
            } else {
                PolicyAction::Ask
            }
        }
        RemotePolicy::Full => match pick_auto_approve_option(options, true)
            .and_then(|id| id.as_str().map(str::to_string))
        {
            Some(option) => PolicyAction::Approve(option),
            None => PolicyAction::Ask,
        },
    }
}

#[cfg(test)]
mod tests {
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
}
