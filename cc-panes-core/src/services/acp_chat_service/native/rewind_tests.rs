use super::super::tests::Fixture;
use super::*;

/// 有真实回合历史的最小 App Server；argv[1] 选择故障。
const SERVER: &str = r#"
import json,sys
mode=sys.argv[1] if len(sys.argv)>1 else ''
turns=[]
def send(v): print(json.dumps(v),flush=True)
def refuse(i): send({'id':i,'error':{'code':-32600,'message':'refused'}})
def user(p): return {'type':'userMessage','id':'u','content':p['input']}
for line in sys.stdin:
 v=json.loads(line);m=v.get('method');p=v.get('params',{});i=v.get('id')
 def result(r): send({'id':i,'result':r})
 if i is None:continue
 if m=='thread/start':result({'thread':{'id':'t','status':{'type':'idle'},'turns':[]},'cwd':p['cwd'],'model':'m'})
 elif m=='model/list':result({'data':[],'nextCursor':None})
 elif m=='turn/start':
  turn={'id':'turn-%d'%(len(turns)+1),'status':'completed','items':[user(p)]};turns.append(turn)
  result({'turn':{'id':turn['id']}})
  if p['input'][-1].get('text')!='wait':send({'method':'turn/completed','params':{'threadId':'t','turn':{'id':turn['id'],'status':'completed'}}})
 elif m=='turn/steer':
  turns[-1]['items'].append(user(p));result({'turnId':turns[-1]['id']})
  send({'method':'turn/completed','params':{'threadId':'t','turn':{'id':turns[-1]['id'],'status':'completed'}}})
 elif m=='thread/read':result({'thread':{'id':'t','historyMode':'legacy' if mode=='legacy' else 'paginated'}})
 elif m=='thread/turns/list':
  assert p.get('deferImages') or p['itemsView']=='notLoaded'
  size=min(p['limit'],2) if mode!='huge' else p['limit']
  at=int(p.get('cursor') or 0);page=turns[::-1][at:at+size]
  if mode=='huge' and size>1:page=page+[{'id':'pad','items':[],'pad':'x'*(17*1024*1024)}]
  result({'data':page,'nextCursor':str(at+size) if at+size<len(turns) else None})
 elif m=='thread/revert' and mode!='refuse':
  turns=turns[:[t['id'] for t in turns].index(p['beforeTurnId'])];result({'thread':{'id':'t','turns':[]}})
 elif m=='thread/backgroundTerminals/list':result({'data':[],'nextCursor':None})
 elif m=='initialize':result({})
 else:refuse(i)
"#;

fn text(value: &str) -> Vec<Value> {
    vec![json!({"type":"text","text":value})]
}
fn request(messages: &[&str], has_previous: bool, apply: bool) -> RewindRequest {
    RewindRequest {
        messages: messages.iter().map(|value| text(value)).collect(),
        has_previous,
        apply,
    }
}

async fn chat(mode: &str, prompts: &[&str]) -> Fixture {
    let f = Fixture::new().await;
    let script = f._temp.path().join("rewind.py");
    std::fs::write(&script, SERVER).unwrap();
    let mut spec = f.spec.clone();
    spec.args = vec!["-u".into(), script.to_string_lossy().into(), mode.into()];
    f.start("chat", spec).await.unwrap();
    for prompt in prompts {
        f.service
            .prompt_and_wait("chat", text(prompt))
            .await
            .unwrap();
    }
    f
}

#[tokio::test]
async fn reverts_the_thread_to_just_before_the_edited_message() {
    let f = chat("", &["one", "two", "three", "four"]).await;
    let rewind = |request| f.service.rewind("chat", request);
    let check = rewind(request(&["one", "two", "three", "four"], true, false)).await;
    assert_eq!(check.unwrap(), RewindOutcome::Ready);
    let done = rewind(request(&["one", "two", "three", "four"], true, true)).await;
    assert_eq!(done.unwrap(), RewindOutcome::Rewound);
    // 只剩第一轮，再从头编辑也可以。
    let stale = rewind(request(&["one", "two"], true, true)).await;
    assert_eq!(stale.unwrap(), RewindOutcome::Unsupported);
    let first = rewind(request(&["one"], false, true)).await;
    assert_eq!(first.unwrap(), RewindOutcome::Rewound);
    f.service.cleanup_all().await;
}

#[tokio::test]
async fn leaves_the_thread_alone_when_it_cannot_revert() {
    for mode in ["legacy", "refuse"] {
        let f = chat(mode, &["one", "two"]).await;
        let outcome = f
            .service
            .rewind("chat", request(&["one", "two"], true, true))
            .await;
        assert_eq!(outcome.unwrap(), RewindOutcome::Unsupported, "{mode}");
        assert_eq!(
            f.service.snapshot("chat").await.unwrap().phase,
            AcpChatPhase::Ready
        );
        f.service.cleanup_all().await;
    }
}

#[tokio::test]
async fn a_steered_message_is_not_a_turn_of_its_own_and_a_running_turn_is_refused() {
    let f = chat("", &["one"]).await;
    f.service.prompt("chat", text("wait")).await.unwrap();
    assert!(f
        .service
        .rewind("chat", request(&["one", "wait"], true, true))
        .await
        .is_err());
    let user = UserPrompt::desktop();
    let steered = f.service.steer("chat", text("also"), user).await.unwrap();
    assert_eq!(steered, SteerOutcome::Accepted);
    while f.service.snapshot("chat").await.unwrap().phase != AcpChatPhase::Ready {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let steered = request(&["wait", "also"], true, true);
    assert_eq!(
        f.service.rewind("chat", steered).await.unwrap(),
        RewindOutcome::Unsupported
    );
    let opener = request(&["one", "wait", "also"], true, true);
    assert_eq!(
        f.service.rewind("chat", opener).await.unwrap(),
        RewindOutcome::Rewound
    );
    f.service.cleanup_all().await;
}

fn native(turn: &str, content: Value) -> NativeMessage {
    user_messages(&json!({"id":turn,"items":[{"type":"userMessage","content":content}]})).remove(0)
}

#[test]
fn matches_attachments_by_shape_and_rejects_any_difference() {
    let history = [
        native("a", json!([{"type":"text","text":"same"}])),
        native(
            "b",
            json!([{"type":"image","url":"data:image/png;base64,AA=="},{"type":"text","text":"x.rs: file:///x.rs"},{"type":"text","text":"look"}]),
        ),
    ];
    let look = vec![
        json!({"type":"image","mimeType":"image/png"}),
        json!({"type":"resource_link","name":"x.rs","uri":"file:///x.rs"}),
        json!({"type":"text","text":"look"}),
    ];
    let ask = |messages: Vec<Vec<Value>>, has_previous| {
        let request = RewindRequest {
            messages,
            has_previous,
            apply: false,
        };
        match_turn(&history, &request)
    };
    assert_eq!(
        ask(vec![text("same"), look.clone()], true).as_deref(),
        Some("b")
    );
    // 前一条对不上、少一条、多一条都不猜。
    assert_eq!(ask(vec![text("other"), look.clone()], true), None);
    assert_eq!(ask(vec![look.clone()], false), None);
    assert_eq!(ask(vec![text("same"), text("same"), look], true), None);
    assert_eq!(ask(vec![], false), None);
    assert_eq!(ask(vec![text("same"), vec![]], true), None);
}

#[test]
fn never_drops_the_message_that_carried_the_handoff_context() {
    let history = [native(
        "a",
        json!([{"type":"text","text":"<handoff_context>\nold"},{"type":"text","text":"hi"}]),
    )];
    assert_eq!(match_turn(&history, &request(&["hi"], false, true)), None);
}

#[tokio::test]
async fn an_active_goal_counts_as_busy_even_between_its_turns() {
    let f = chat("", &["one", "two"]).await;
    let session = f.service.native_session("chat").await.unwrap();
    session.snapshot.write().await.goal =
        ChatGoal::parse(&json!({"objective":"ship","status":"active"}));
    let refused = f
        .service
        .rewind("chat", request(&["one", "two"], true, true))
        .await;
    assert_eq!(refused.unwrap_err().code(), Some("ACP_TURN_IN_PROGRESS"));
    session.snapshot.write().await.goal = None;
    let done = f
        .service
        .rewind("chat", request(&["one", "two"], true, true))
        .await;
    assert_eq!(done.unwrap(), RewindOutcome::Rewound);
}

#[tokio::test]
async fn an_oversized_history_page_is_retried_smaller_and_keeps_the_session() {
    let f = chat("huge", &["one", "two", "three"]).await;
    let check = f
        .service
        .rewind("chat", request(&["one", "two", "three"], true, false))
        .await;
    assert_eq!(check.unwrap(), RewindOutcome::Ready);
    f.service
        .prompt_and_wait("chat", text("still here"))
        .await
        .unwrap();
    f.service.cleanup_all().await;
}
