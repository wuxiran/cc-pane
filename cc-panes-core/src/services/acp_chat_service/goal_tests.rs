use super::*;
use crate::events::NoopEmitter;

const AGENT: &str = r#"
import json,sys
pending=None
def out(**v): print(json.dumps(dict(jsonrpc='2.0',**v)),flush=True)
def goal(g): out(method='session/update',params={'sessionId':'s','update':{'sessionUpdate':'session_info_update','_meta':{'goal':g}}})
for line in sys.stdin:
 r=json.loads(line);m=r.get('method');i=r.get('id')
 if m=='initialize':
  v={'protocolVersion':1,'agentCapabilities':{}}
  if sys.argv[1]=='goals':v['_meta']={'goal':{'version':1,'controlMethod':'_session/goal','actions':['set','clear']}}
  out(id=i,result=v)
 elif m=='session/new':out(id=i,result={'sessionId':'s'})
 elif m=='session/prompt':
  text=r['params']['prompt'][0]['text']
  if text=='/goal clear':goal(None);out(id=i,result={'stopReason':'end_turn'});continue
  assert text.startswith('/goal '),text
  goal({'objective':text[6:],'status':'active','iterations':2,'lastReason':'not yet','createdAt':1})
  if text=='/goal quick':goal(None);out(id=i,result={'stopReason':'end_turn'})
  else:pending=i
 elif m=='session/cancel':out(id=pending,result={'stopReason':'cancelled'})
 elif m=='_session/goal':
  assert r['params']=={'sessionId':'s','action':'clear'}
  goal(None);out(id=i,result={});out(id=pending,result={'stopReason':'end_turn'})
 elif i is not None:out(id=i,result={})
"#;

async fn started(mode: &str) -> (tempfile::TempDir, Arc<AcpChatService>) {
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
    (temp, service)
}

async fn goal(service: &Arc<AcpChatService>, action: GoalAction) -> AppResult<GoalOutcome> {
    service.goal("chat", action, UserPrompt::desktop()).await
}

fn set(objective: &str) -> GoalAction {
    GoalAction::Set {
        objective: objective.into(),
    }
}

async fn until(service: &Arc<AcpChatService>, check: impl Fn(&AcpChatSnapshot) -> bool) {
    for _ in 0..1000 {
        if check(&service.snapshot("chat").await.unwrap()) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("timed out: {:?}", service.snapshot("chat").await);
}

#[tokio::test]
async fn an_acp_goal_is_one_tracked_turn_that_can_be_cleared_or_stopped() {
    let (_temp, service) = started("goals").await;
    // 隐藏前言不能挤掉开头的 /goal，留给下一条普通消息。
    service.set_next_prompt_preamble("chat", Some("persona".into()));
    assert_eq!(
        goal(&service, set("tests pass")).await.unwrap(),
        GoalOutcome::Started
    );
    until(&service, |snap| {
        snap.phase == AcpChatPhase::Generating
            && snap.goal.as_ref().is_some_and(|goal| {
                goal.is_active() && goal.objective == "tests pass" && goal.iterations == Some(2)
            })
    })
    .await;
    assert_eq!(service.preambles.peek("chat").as_deref(), Some("persona"));
    let busy = goal(&service, set("another")).await.unwrap_err();
    assert_eq!(busy.code(), Some("ACP_TURN_IN_PROGRESS"));
    assert_eq!(
        goal(&service, GoalAction::Pause).await.unwrap(),
        GoalOutcome::Unsupported
    );
    assert_eq!(
        goal(&service, GoalAction::Clear).await.unwrap(),
        GoalOutcome::Applied
    );
    until(&service, |snap| {
        snap.phase == AcpChatPhase::Ready && snap.goal.is_none()
    })
    .await;

    goal(&service, set("again")).await.unwrap();
    until(&service, |snap| snap.goal.is_some()).await;
    service.cancel("chat").await.unwrap();
    // Claude 停止后保留目标，但不会自己再开工。
    until(&service, |snap| {
        snap.phase == AcpChatPhase::Ready && snap.goal.is_some()
    })
    .await;
    assert_eq!(
        goal(&service, GoalAction::Clear).await.unwrap(),
        GoalOutcome::Started
    );
    until(&service, |snap| {
        snap.phase == AcpChatPhase::Ready && snap.goal.is_none()
    })
    .await;
    service.stop("chat").await.unwrap();
}

#[tokio::test]
async fn a_goal_the_agent_drops_is_reported_as_ended() {
    let (_temp, service) = started("goals").await;
    goal(&service, set("quick")).await.unwrap();
    until(&service, |snap| {
        snap.goal
            .as_ref()
            .is_some_and(|goal| goal.status == "ended")
    })
    .await;
    service.stop("chat").await.unwrap();
}

#[tokio::test]
async fn agents_without_goals_never_receive_one() {
    let (_temp, service) = started("plain").await;
    assert_eq!(
        goal(&service, set("tests pass")).await.unwrap(),
        GoalOutcome::Unsupported
    );
    assert_eq!(
        service.snapshot("chat").await.unwrap().phase,
        AcpChatPhase::Ready
    );
    service.stop("chat").await.unwrap();
}

#[tokio::test]
async fn a_goal_that_continues_by_itself_never_looks_idle_in_the_chat_list() {
    let (_temp, service) = started("goals").await;
    let mut snapshot = service.snapshot("chat").await.unwrap();
    assert_eq!(shown_phase(&snapshot), AcpChatPhase::Ready);
    snapshot.goal = ChatGoal::parse(&json!({"objective":"ship","status":"active"}));
    // 不能暂停的引擎要等用户发消息，照实显示空闲。
    assert_eq!(shown_phase(&snapshot), AcpChatPhase::Ready);
    snapshot.goal_actions.push("pause".into());
    assert_eq!(shown_phase(&snapshot), AcpChatPhase::Generating);
    snapshot.goal.as_mut().unwrap().status = "paused".into();
    assert_eq!(shown_phase(&snapshot), AcpChatPhase::Ready);
    service.cleanup_all().await;
}

#[tokio::test]
async fn a_goal_stays_visible_when_clearing_it_could_not_be_sent() {
    let (_temp, service) = started("goals").await;
    let session = service.session("chat").await.unwrap();
    {
        let mut snapshot = session.snapshot.write().await;
        snapshot.goal = ChatGoal::parse(&json!({"objective":"ship","status":"active"}));
        snapshot.phase = AcpChatPhase::Failed;
    }
    assert!(goal(&service, GoalAction::Clear).await.is_err());
    let goal = service.snapshot("chat").await.unwrap().goal.unwrap();
    assert_eq!(goal.objective, "ship");
    service.stop("chat").await.unwrap();
}
