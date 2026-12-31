use super::*;
use crate::events::NoopEmitter;

const AGENT: &str = r#"
import json,sys
pending=None
def out(**v): print(json.dumps(dict(jsonrpc='2.0',**v)),flush=True)
for line in sys.stdin:
 r=json.loads(line);m=r.get('method');i=r.get('id')
 if m=='initialize':
  v={'protocolVersion':1,'agentCapabilities':{}}
  if sys.argv[1].startswith('steers'):v['_meta']={'steering':{'supported':True}}
  out(id=i,result=v)
 elif m=='session/new':out(id=i,result={'sessionId':'s'})
 elif m=='session/prompt':pending=i
 elif m=='session/cancel':
  if sys.argv[1]=='steers-slow-cancel':continue
  out(id=pending,result={'stopReason':'cancelled'});pending=None
 elif m=='_session/steering':
  text=r['params']['prompt'][0]['text']
  assert r['params']['_meta']['steering']['idleBehavior']=='promptRequired'
  if text=='late':out(id=i,result={'outcome':'promptRequired'})
  elif text=='refuse':out(id=i,error={'code':-32603,'message':'ended'})
  else:out(id=i,result={'outcome':'injected'})
 elif i is not None:out(id=i,result={})
"#;

fn text(value: &str) -> Vec<Value> {
    vec![json!({"type":"text","text":value})]
}

async fn generating(mode: &str) -> (tempfile::TempDir, Arc<AcpChatService>) {
    let temp = tempfile::tempdir().unwrap();
    let service = Arc::new(AcpChatService::new(temp.path().join("agent-chats")));
    let spec = AcpLaunchSpec {
        engine_id: "fixture".into(),
        command: if cfg!(windows) { "python" } else { "python3" }.into(),
        args: ["-I", "-u", "-c", AGENT, mode].map(String::from).to_vec(),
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
        .start(Arc::new(NoopEmitter), "chat".into(), spec)
        .await
        .unwrap();
    assert_eq!(steer(&service, "idle").await, SteerOutcome::Deferred);
    service.prompt("chat", text("work")).await.unwrap();
    (temp, service)
}

async fn steer(service: &Arc<AcpChatService>, value: &str) -> SteerOutcome {
    service
        .steer("chat", text(value), UserPrompt::desktop())
        .await
        .unwrap()
}

#[tokio::test]
async fn agents_that_advertise_steering_take_the_message_into_the_turn() {
    let (_temp, service) = generating("steers").await;
    assert_eq!(steer(&service, "also this").await, SteerOutcome::Accepted);
    assert_eq!(steer(&service, "late").await, SteerOutcome::Deferred);
    assert_eq!(steer(&service, "refuse").await, SteerOutcome::Deferred);
    assert_eq!(steer(&service, "/compact").await, SteerOutcome::Deferred);
    assert_eq!(
        service.snapshot("chat").await.unwrap().phase,
        AcpChatPhase::Generating
    );
    service.stop("chat").await.unwrap();
}

#[tokio::test]
async fn other_agents_report_that_they_cannot_steer() {
    let (_temp, service) = generating("plain").await;
    assert_eq!(
        steer(&service, "also this").await,
        SteerOutcome::Unsupported
    );
    service.stop("chat").await.unwrap();
}

#[test]
fn skills_and_commands_are_told_apart_from_ordinary_text() {
    assert_eq!(
        dollar_names(&text(
            "run $review-code, (then $plug:lint) or $HOME; costs $100"
        )),
        ["review-code", "plug:lint", "HOME"]
    );
    assert!(dollar_names(&text("$ and $$ and 5$")).is_empty());
    assert!(is_command(&text("/compact now")));
    assert!(!is_command(&text("/Users/a/file is broken")));
    assert!(!is_command(&text("see /compact")));
}

#[tokio::test]
async fn a_turn_that_is_being_stopped_takes_no_more_messages() {
    let (_temp, service) = generating("steers-slow-cancel").await;
    assert_eq!(steer(&service, "before").await, SteerOutcome::Accepted);
    service.cancel("chat").await.unwrap();
    assert_eq!(
        service.snapshot("chat").await.unwrap().phase,
        AcpChatPhase::Generating
    );
    assert_eq!(steer(&service, "too late").await, SteerOutcome::Deferred);
    service.stop("chat").await.unwrap();
}
