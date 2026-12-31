use super::*;

fn text(value: &str) -> Vec<Value> {
    vec![json!({"type":"text","text":value})]
}

fn set(objective: &str) -> GoalAction {
    GoalAction::Set {
        objective: objective.into(),
    }
}

impl Fixture {
    async fn goal(&self, action: GoalAction) -> AppResult<GoalOutcome> {
        self.service
            .goal("chat", action, UserPrompt::desktop())
            .await
    }
    async fn snap(&self) -> AcpChatSnapshot {
        self.service.snapshot("chat").await.unwrap()
    }
    async fn status(&self) -> Option<String> {
        self.snap().await.goal.map(|goal| goal.status)
    }
    async fn until(&self, what: &str, check: impl Fn(&AcpChatSnapshot) -> bool) {
        for _ in 0..1500 {
            if check(&self.snap().await) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("timed out: {what}; {:?}", self.snap().await);
    }
    fn calls(&self, method: &str) -> Vec<Value> {
        std::fs::read_to_string(self.cwd.join("rpc-trace.jsonl"))
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .filter(|call| call["method"] == method)
            .map(|call| call["params"].clone())
            .collect()
    }
    fn said(&self) -> String {
        self.events
            .lock()
            .unwrap()
            .iter()
            .filter(|event| event.payload["update"]["sessionUpdate"] == "agent_message_chunk")
            .filter_map(|event| event.payload["update"]["content"]["text"].as_str())
            .collect()
    }
    async fn run_statuses(&self) -> Vec<String> {
        self.service
            .list_run_records(journal::RunFilter {
                chat_id: Some("chat".into()),
                ..Default::default()
            })
            .await
            .unwrap()
            .runs
            .into_iter()
            .map(|run| run.status)
            .collect()
    }
}

#[tokio::test]
async fn turns_codex_starts_for_a_goal_are_recorded_like_any_other() {
    let f = Fixture::new().await;
    let notices = Arc::new(SyncMutex::new(0));
    let seen = notices.clone();
    *f.service.turn_notifier.write().unwrap() = Some(Box::new(move |_| *seen.lock().unwrap() += 1));
    f.start("chat", f.spec.clone()).await.unwrap();
    f.service
        .set_config_option("chat", "mode".into(), json!("read-only"))
        .await
        .unwrap();
    assert_eq!(f.goal(set("finish")).await.unwrap(), GoalOutcome::Started);
    f.until("goal complete", |snap| {
        snap.phase == AcpChatPhase::Ready
            && snap.goal.as_ref().is_some_and(|g| g.status == "complete")
    })
    .await;
    assert_eq!(f.said(), "[goal-1][goal-2]");
    assert_eq!(f.run_statuses().await, ["completed", "completed"]);
    assert_eq!(f.service.checkpoints.list("chat").unwrap().len(), 2);
    // 中间那轮不打扰，只在目标收尾时通知一次。
    assert_eq!(*notices.lock().unwrap(), 1);
    // Codex 自己开的回合用的是用户当前选的权限。
    let settings = f.calls("thread/settings/update");
    assert_eq!(settings[0]["sandboxPolicy"]["type"], "readOnly");
    assert!(settings[0].get("input").is_none());
    assert!(f.calls("turn/start").is_empty());
    f.service.cleanup_all().await;
}

#[tokio::test]
async fn stop_pauses_the_goal_and_nothing_starts_afterwards() {
    let f = Fixture::new().await;
    f.start("chat", f.spec.clone()).await.unwrap();
    f.goal(set("hold")).await.unwrap();
    assert_eq!(f.snap().await.phase, AcpChatPhase::Generating);
    assert!(f.service.has_active_turns_now());
    f.service.cancel("chat").await.unwrap();
    assert_eq!(f.event("turn_ended").await["stopReason"], "cancelled");
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(f.snap().await.phase, AcpChatPhase::Ready);
    assert_eq!(f.status().await.as_deref(), Some("paused"));
    assert_eq!(f.said(), "[goal-1]");
    assert_eq!(
        f.goal(GoalAction::Resume).await.unwrap(),
        GoalOutcome::Started
    );
    assert_eq!(f.snap().await.phase, AcpChatPhase::Generating);
    assert_eq!(
        f.goal(GoalAction::Pause).await.unwrap(),
        GoalOutcome::Applied
    );
    // 暂停不打断当前回合。
    assert_eq!(f.snap().await.phase, AcpChatPhase::Generating);
    assert_eq!(
        f.goal(GoalAction::Clear).await.unwrap(),
        GoalOutcome::Applied
    );
    assert_eq!(f.status().await, None);
    f.service.cleanup_all().await;
}

#[tokio::test]
async fn stop_holds_even_when_codex_never_confirms_the_pause() {
    let f = Fixture::new().await;
    f.start("chat", f.spec.clone()).await.unwrap();
    f.goal(set("stubborn")).await.unwrap();
    // fixture 不回应暂停，而且打断后立刻再开一轮。
    f.service.cancel("chat").await.unwrap();
    for _ in 0..3000 {
        if f.calls("turn/interrupt").len() >= 3 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let interrupted = f.calls("turn/interrupt");
    assert_eq!(interrupted[0]["turnId"], "goal-1");
    assert_eq!(interrupted[1]["turnId"], "goal-2");
    assert_eq!(interrupted[2]["turnId"], "goal-3");
    assert_eq!(f.status().await.as_deref(), Some("paused"));
    // 一直不确认就结束会话，不会没完没了。
    f.until("session closed", |snap| snap.phase == AcpChatPhase::Failed)
        .await;
    assert!(f.snap().await.error.unwrap().contains("stopped"));
    // 停止之后的回合不留记录、不建检查点。
    assert_eq!(f.run_statuses().await, ["cancelled"]);
    assert_eq!(f.service.checkpoints.list("chat").unwrap().len(), 1);
    f.service.cleanup_all().await;
}

#[tokio::test]
async fn approvals_steering_and_late_messages_reach_a_goal_turn() {
    let f = Fixture::new().await;
    f.start("chat", f.spec.clone()).await.unwrap();
    f.goal(set("approve")).await.unwrap();
    let request = f.event("permission_request").await;
    let user = UserPrompt::new(Some("steered".into()), "desktop");
    assert_eq!(
        f.service.steer("chat", text("hint"), user).await.unwrap(),
        SteerOutcome::Accepted
    );
    // 排队消息赶不上 30ms 的空档：并进这一轮，而不是报「回合进行中」。
    let user = UserPrompt::new(Some("queued".into()), "desktop");
    f.service
        .prompt_from("chat", text("queued"), user)
        .await
        .unwrap();
    assert!(f.said().contains("steered: hint"));
    assert_eq!(f.calls("turn/steer").len(), 2);
    assert!(f.calls("turn/start").is_empty());
    let refused = f.service.prompt("chat", text("use $review")).await;
    let refused = refused.unwrap_err();
    assert_eq!(refused.code(), Some("ACP_TURN_IN_PROGRESS"));
    assert!(refused.to_string().contains("pause the goal"));
    // 只是长得像：没有这个技能，或者已停用，照常并入。
    f.service
        .prompt("chat", text("rename $emit and $off"))
        .await
        .unwrap();
    let refused = f.service.prompt("chat", text("refuse")).await;
    assert_eq!(refused.unwrap_err().code(), Some("ACP_TURN_IN_PROGRESS"));
    f.service
        .respond_permission(
            "chat",
            request["requestKey"].as_str().unwrap().into(),
            Some("accept".into()),
        )
        .await
        .unwrap();
    f.event("turn_ended").await;
    f.service.cleanup_all().await;
}

#[tokio::test]
async fn a_refused_goal_changes_nothing() {
    let f = Fixture::new().await;
    f.start("chat", f.spec.clone()).await.unwrap();
    assert!(f.goal(set("refuse")).await.is_err());
    assert!(f.goal(set("  ")).await.is_err());
    let snapshot = f.snap().await;
    assert_eq!(snapshot.phase, AcpChatPhase::Ready);
    assert_eq!(snapshot.goal, None);
    f.service.cleanup_all().await;
}

#[tokio::test]
async fn a_resumed_goal_is_shown_paused_instead_of_running_on_its_own() {
    let f = Fixture::new().await;
    let mut spec = f.spec.clone();
    spec.resume_acp_session_id = Some("with-goal".into());
    let ready = f.start("chat", spec).await.unwrap();
    let goal = ready.goal.unwrap();
    assert_eq!(
        (goal.status.as_str(), goal.tokens_used),
        ("paused", Some(7))
    );
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(f.snap().await.phase, AcpChatPhase::Ready);
    assert!(!f.said().contains("[goal-1]"));
    assert_eq!(
        f.goal(GoalAction::Resume).await.unwrap(),
        GoalOutcome::Started
    );
    f.service.cleanup_all().await;
}

#[tokio::test]
async fn a_slow_checkpoint_neither_loses_events_nor_closes_codex() {
    let f = Fixture::new().await;
    f.start("chat", f.spec.clone()).await.unwrap();
    let stalled = f.service.checkpoints.stall();
    let release = async {
        // 远多于传输层能替我们攒的 256 条。
        tokio::time::sleep(Duration::from_millis(800)).await;
        assert_eq!(f.said(), "");
        drop(stalled);
    };
    let (outcome, ()) = tokio::join!(f.goal(set("flood")), release);
    assert_eq!(outcome.unwrap(), GoalOutcome::Started);
    let expected: String = (0..1000).map(|n| format!("{n},")).collect();
    f.until("all output", |_| f.said().ends_with("999,")).await;
    assert_eq!(f.said(), format!("[goal-1]{expected}"));
    assert_eq!(f.snap().await.phase, AcpChatPhase::Generating);
    f.service.cancel("chat").await.unwrap();
    f.event("turn_ended").await;
    // 快照拍下时这一轮已经在跑命令：不能当成「开始前」的状态来恢复。
    let checkpoints = f.service.checkpoints.list("chat").unwrap();
    assert_eq!(
        checkpoints[0].unavailable_reason.as_deref(),
        Some(goal::OVERLAP_REASON)
    );
    f.service.cleanup_all().await;
}

#[tokio::test]
async fn stop_does_not_wait_for_a_checkpoint() {
    let f = Fixture::new().await;
    f.start("chat", f.spec.clone()).await.unwrap();
    let stalled = f.service.checkpoints.stall();
    let stop = async {
        while f.calls("thread/goal/set").is_empty() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
        let interrupted = async {
            while f.calls("turn/interrupt").is_empty() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            drop(stalled);
        };
        let (cancelled, ()) = tokio::join!(f.service.cancel("chat"), interrupted);
        cancelled.unwrap();
    };
    let _ = tokio::join!(f.goal(set("hold")), stop);
    f.until("stopped", |snap| snap.phase == AcpChatPhase::Ready)
        .await;
    assert_eq!(f.calls("turn/interrupt").len(), 1);
    assert_eq!(f.status().await.as_deref(), Some("paused"));
    // 停止之后照常能发消息。
    f.service
        .prompt_and_wait("chat", text("again"))
        .await
        .unwrap();
    f.service.cleanup_all().await;
}

#[tokio::test]
async fn an_active_goal_blocks_file_restore_between_its_turns() {
    let f = Fixture::new().await;
    f.start("chat", f.spec.clone()).await.unwrap();
    let repository = dunce::canonicalize(&f.cwd).unwrap();
    assert!(!f.service.has_background_tools_in(&repository).await);
    let session = f.service.native_session("chat").await.unwrap();
    session.snapshot.write().await.goal =
        ChatGoal::parse(&json!({"objective":"ship","status":"active"}));
    assert!(f.service.has_background_tools_in(&repository).await);
    f.service.cleanup_all().await;
}
