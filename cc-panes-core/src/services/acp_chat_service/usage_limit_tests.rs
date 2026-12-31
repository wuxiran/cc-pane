use super::*;
use crate::events::EventEmitter;

const RESET: i64 = 4_000_000_000;

fn rejected() -> Value {
    json!({"status":"rejected","rateLimitType":"five_hour","resetsAt":RESET})
}

fn usage_update(info: Value) -> Value {
    json!({"update":{"sessionUpdate":"usage_update","_meta":{"_claude/rateLimit":info}}})
}

fn error(message: &str, data: Value) -> Value {
    json!({"code":-32603,"message":format!("Internal error: {message}"),"data":data})
}

fn known() -> Option<Value> {
    Some(json!({"resetsAt": RESET * 1000}))
}

fn unknown() -> Option<Value> {
    Some(json!({"resetsAt": null}))
}

#[test]
fn claude_error_data_carries_the_limit_and_its_reset_time() {
    let state = ClaudeRateLimit::default();
    let data = json!({"errorKind":"rate_limit","rateLimit":rejected()});
    assert_eq!(state.classify(&error("anything", data)), known());
}

#[test]
fn older_adapters_report_the_limit_in_an_earlier_usage_update() {
    let mut state = ClaudeRateLimit::default();
    state.observe(&usage_update(rejected()));
    let limited = error("anything", json!({"errorKind":"rate_limit"}));
    assert_eq!(state.classify(&limited), known());
    // 上一轮的信息不能单独把这一轮的瞬时 429 认成额度用尽……
    state.begin_turn();
    assert_eq!(state.classify(&limited), None);
    // ……但同一个进程同一个账号，句式确认后重置时间仍然可用。
    let text = error(
        "You've hit your session limit · resets 3pm (Asia/Tokyo)",
        json!({"errorKind":"rate_limit"}),
    );
    assert_eq!(state.classify(&text), known());
    state.observe(&usage_update(json!({"status":"allowed","resetsAt":RESET})));
    assert_eq!(state.classify(&text), unknown());
}

#[test]
fn claude_text_is_only_a_narrow_last_resort() {
    let state = ClaudeRateLimit::default();
    let classify = |text: &str| state.classify(&error(text, json!({"errorKind":"rate_limit"})));
    for text in [
        "You've hit your limit · resets 3pm (Asia/Tokyo)",
        "You've hit your usage limit",
        "You've reached your weekly limit.",
        "You've hit your Opus limit · resets Oct 9, 5pm (Asia/Tokyo)",
    ] {
        assert_eq!(classify(text), unknown(), "{text}");
    }
    for text in [
        "API Error: 429 Too Many Requests",
        "Server is temporarily limiting requests (not your usage limit)",
        "I explained that You've hit your usage limit",
        "You've hit your monthly spend limit · /usage-credits to raise it",
        "You've hit your org's monthly usage limit",
        "You've hit your channel's monthly spend limit.",
        "You're out of usage credits",
    ] {
        assert_eq!(classify(text), None, "{text}");
    }
}

#[test]
fn other_claude_failures_never_count_as_a_usage_limit() {
    let mut state = ClaudeRateLimit::default();
    state.observe(&usage_update(rejected()));
    for kind in [
        "overloaded",
        "authentication_failed",
        "billing_error",
        "server_error",
    ] {
        let data = json!({"errorKind":kind});
        assert_eq!(
            state.classify(&error("You've hit your limit", data)),
            None,
            "{kind}"
        );
    }
    for info in [
        json!({"status":"allowed_warning","resetsAt":RESET}),
        json!({"status":"rejected","rateLimitType":"overage","resetsAt":RESET}),
        json!({"status":"rejected","errorCode":"credits_required","resetsAt":RESET}),
    ] {
        let data = json!({"errorKind":"rate_limit","rateLimit":info});
        assert_eq!(state.classify(&error("Try again", data)), None);
    }
}

fn codex(response: Value) -> Option<Value> {
    let mut limits = CodexRateLimits::default();
    limits.replace(&response);
    limits.classify()
}

#[test]
fn codex_reset_time_must_be_unambiguous() {
    let window = |used: i64, at: Value| json!({"usedPercent":used,"resetsAt":at});
    // 两个窗口都用尽：等晚的那个。
    assert_eq!(
        codex(json!({"rateLimits":{
            "primary":window(100, json!(RESET - 5)),"secondary":window(100, json!(RESET))
        }})),
        known()
    );
    for buckets in [
        json!({"a":{"primary":window(80, json!(RESET))}}),
        json!({"a":{"primary":window(100, Value::Null)}}),
        json!({"a":{"primary":window(100, json!(RESET)),"secondary":window(100, Value::Null)}}),
        json!({"a":{"primary":window(100, json!(RESET))},"b":{"primary":window(100, json!(RESET))}}),
    ] {
        assert_eq!(
            codex(json!({"rateLimits":{},"rateLimitsByLimitId":buckets})),
            unknown()
        );
    }
    assert_eq!(
        codex(json!({"rateLimits":{"rateLimitReachedType":"workspace_member_credits_depleted"}})),
        None
    );
}

#[test]
fn sparse_codex_updates_do_not_erase_known_values() {
    let mut limits = CodexRateLimits::default();
    limits.observe(&json!({"rateLimits":{"primary":{"usedPercent":100,"resetsAt":RESET}}}));
    limits.observe(&json!({"rateLimits":{"primary":null,"planType":"plus"}}));
    assert_eq!(limits.classify(), known());
}

struct Recorder(std::sync::Mutex<Vec<Value>>);

impl EventEmitter for Recorder {
    fn emit(&self, _event: &str, payload: Value) -> anyhow::Result<()> {
        self.0.lock().unwrap().push(payload);
        Ok(())
    }
}

const AGENT: &str = r#"
import json,sys
def out(**v): print(json.dumps(dict(jsonrpc='2.0',**v)),flush=True)
for line in sys.stdin:
 r=json.loads(line);m=r.get('method');i=r.get('id')
 if m=='initialize':out(id=i,result={'protocolVersion':1,'agentCapabilities':{}})
 elif m=='session/new':out(id=i,result={'sessionId':'s'})
 elif m=='session/prompt':
  out(method='session/update',params={'sessionId':'s','update':{'sessionUpdate':'usage_update','used':1,'size':2,'_meta':{'_claude/rateLimit':{'status':'rejected','resetsAt':4000000000}}}})
  out(id=i,error={'code':-32603,'message':'Internal error: refused','data':{'errorKind':r['params']['prompt'][0]['text']}})
 elif i is not None:out(id=i,result={})
"#;

#[tokio::test]
async fn a_refused_acp_turn_ends_with_the_limit_attached() {
    for (kind, expected) in [
        ("rate_limit", json!({"resetsAt": RESET * 1000})),
        ("overloaded", Value::Null),
    ] {
        let temp = tempfile::tempdir().unwrap();
        let service = Arc::new(AcpChatService::new(temp.path().join("agent-chats")));
        let events = Arc::new(Recorder(Default::default()));
        let spec = AcpLaunchSpec {
            engine_id: "fixture".into(),
            command: if cfg!(windows) { "python" } else { "python3" }.into(),
            args: ["-I", "-u", "-c", AGENT].map(String::from).to_vec(),
            cwd: temp.path().to_string_lossy().into(),
            mcp_servers: vec![],
            resume_acp_session_id: None,
            fork_acp_session_id: None,
            auto_approve_kinds: vec![],
            remote: None,
            env: Vec::new(),
            env_remove: Vec::new(),
            launch_profile_id: None,
            transport_fallback: None,
        };
        service
            .start(events.clone(), "chat".into(), spec)
            .await
            .unwrap();
        let blocks = vec![json!({"type":"text","text":kind})];
        assert!(service.prompt_and_wait("chat", blocks).await.is_err());
        let ended = events
            .0
            .lock()
            .unwrap()
            .iter()
            .find(|event| event["kind"] == "turn_ended")
            .cloned()
            .unwrap();
        assert_eq!(ended["payload"]["stopReason"], "error");
        assert_eq!(ended["payload"]["usageLimit"], expected);
        service.stop("chat").await.unwrap();
    }
}
