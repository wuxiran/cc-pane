use super::*;

fn event(id: &str, kind: PushEventKind) -> PushEvent {
    PushEvent {
        session_id: id.into(),
        kind,
    }
}

fn graph() -> SessionGraph {
    let mut graph = SessionGraph::default();
    graph
        .workers
        .extend(["w1".to_string(), "w2".into(), "w3".into()]);
    graph.master_of.insert("w1".into(), "m".into());
    graph.master_of.insert("w2".into(), "m".into());
    graph.masters.insert("m".into());
    graph.resume_of.insert("fav".into(), "resume-fav".into());
    graph
}

fn own(id: &str, kind: PushEventKind) -> Candidate {
    Candidate {
        session_id: id.into(),
        kind: CandidateKind::Own(kind),
        chat: None,
    }
}

fn chat(id: &str, kind: PushEventKind) -> Candidate {
    Candidate {
        chat: Some(ChatRef {
            engine_id: "claude".into(),
            acp_session_id: Some(format!("acp-{id}")),
            engine_label: "Claude".into(),
            cwd: "/w/demo".into(),
            title: Some("t".into()),
        }),
        ..own(id, kind)
    }
}

#[test]
fn chat_waiting_ignores_scope_but_not_mute() {
    let graph = SessionGraph::default();
    let watch = PushWatch {
        session_ids: vec!["opened".into()],
        resume_ids: vec!["acp-fav".into()],
        muted_session_ids: vec!["muted".into()],
        ..PushWatch::default()
    };
    let wanted = |id: &str, kind| wants(Some(&watch), &chat(id, kind), &graph);
    assert!(wanted("random", PushEventKind::NeedsApproval));
    assert!(wanted("random", PushEventKind::NeedsAnswer));
    assert!(!wanted("muted", PushEventKind::NeedsApproval));
    for kind in [PushEventKind::TurnFinished, PushEventKind::Failed] {
        assert!(!wanted("random", kind.clone()));
        assert!(wanted("opened", kind.clone()));
        assert!(wanted("fav", kind.clone()));
        // 旧版 App（没上报）：只推等处理的
        assert!(!wants(None, &chat("opened", kind), &graph));
    }
    assert!(wants(
        None,
        &chat("random", PushEventKind::NeedsApproval),
        &graph
    ));
    let all = PushWatch {
        scope: WatchScope::All,
        ..PushWatch::default()
    };
    assert!(wants(
        Some(&all),
        &chat("random", PushEventKind::TurnFinished),
        &graph
    ));
}

#[test]
fn workers_bubble_to_master_and_never_notify_themselves() {
    let graph = graph();
    let bubbled = route(&event("w1", PushEventKind::NeedsInput), &graph).unwrap();
    assert_eq!(bubbled.session_id, "m");
    assert_eq!(
        bubbled.kind,
        CandidateKind::Workers {
            failed: false,
            count: 1
        }
    );
    assert!(route(&event("w1", PushEventKind::TurnFinished), &graph).is_none());
    assert!(route(&event("w1", PushEventKind::Exited(Some(0))), &graph).is_none());
    let failed = route(&event("w2", PushEventKind::Exited(Some(2))), &graph).unwrap();
    assert_eq!(
        failed.kind,
        CandidateKind::Workers {
            failed: true,
            count: 1
        }
    );
    // master 不在：落到 worker 自己
    assert_eq!(
        route(&event("w3", PushEventKind::NeedsInput), &graph)
            .unwrap()
            .session_id,
        "w3"
    );
}

#[test]
fn watched_scope_covers_opened_favorites_and_masters_only() {
    let graph = graph();
    let watch = PushWatch {
        session_ids: vec!["opened".into()],
        resume_ids: vec!["resume-fav".into()],
        ..PushWatch::default()
    };
    let finished = PushEventKind::TurnFinished;
    assert!(wants(
        Some(&watch),
        &own("opened", finished.clone()),
        &graph
    ));
    assert!(wants(Some(&watch), &own("fav", finished.clone()), &graph));
    assert!(wants(Some(&watch), &own("m", finished.clone()), &graph));
    assert!(!wants(
        Some(&watch),
        &own("random", finished.clone()),
        &graph
    ));
    assert!(!wants(
        Some(&watch),
        &own("random", PushEventKind::NeedsInput),
        &graph
    ));
    let bubble = route(&event("w1", PushEventKind::NeedsInput), &graph).unwrap();
    assert!(wants(Some(&watch), &bubble, &graph));
}

#[test]
fn all_scope_and_mute_and_legacy() {
    let graph = graph();
    let all = PushWatch {
        scope: WatchScope::All,
        muted_session_ids: vec!["noisy".into()],
        ..PushWatch::default()
    };
    assert!(wants(
        Some(&all),
        &own("random", PushEventKind::TurnFinished),
        &graph
    ));
    assert!(!wants(
        Some(&all),
        &own("noisy", PushEventKind::NeedsInput),
        &graph
    ));
    // 旧版 App（没上报）：只推需要处理的
    assert!(wants(
        None,
        &own("random", PushEventKind::NeedsInput),
        &graph
    ));
    assert!(!wants(
        None,
        &own("random", PushEventKind::TurnFinished),
        &graph
    ));
    assert!(!wants(
        None,
        &own("random", PushEventKind::Exited(Some(1))),
        &graph
    ));
}

#[test]
fn coalescer_caps_one_per_cooldown_and_summarises() {
    let mut coalescer = Coalescer::new();
    let t0 = Instant::now();
    coalescer.offer("phone", own("a", PushEventKind::TurnFinished));
    let first = coalescer.drain(t0, |_| true);
    assert_eq!(
        first,
        vec![(
            "phone".to_string(),
            Outgoing::Single(own("a", PushEventKind::TurnFinished))
        )]
    );
    // 冷却期内：攒着
    coalescer.offer("phone", own("b", PushEventKind::TurnFinished));
    coalescer.offer("phone", own("c", PushEventKind::NeedsInput));
    coalescer.offer("phone", own("b", PushEventKind::TurnFinished));
    assert!(coalescer
        .drain(t0 + Duration::from_secs(30), |_| true)
        .is_empty());
    let later = coalescer.drain(t0 + DEVICE_COOLDOWN, |_| true);
    assert_eq!(
        later,
        vec![(
            "phone".to_string(),
            Outgoing::Summary {
                lead: own("c", PushEventKind::NeedsInput),
                sessions: 2
            }
        )]
    );
    // 发完清空
    assert!(coalescer
        .drain(t0 + DEVICE_COOLDOWN * 3, |_| true)
        .is_empty());
}

#[test]
fn coalescer_merges_worker_bubbles_per_master() {
    let mut coalescer = Coalescer::new();
    let graph = graph();
    coalescer.offer(
        "phone",
        route(&event("w1", PushEventKind::NeedsInput), &graph).unwrap(),
    );
    coalescer.offer(
        "phone",
        route(&event("w2", PushEventKind::Failed), &graph).unwrap(),
    );
    let out = coalescer.drain(Instant::now(), |_| true);
    assert_eq!(
        out[0].1,
        Outgoing::Single(Candidate {
            session_id: "m".into(),
            kind: CandidateKind::Workers {
                failed: false,
                count: 2
            },
            chat: None,
        })
    );
}

#[test]
fn devices_are_limited_independently() {
    let mut coalescer = Coalescer::new();
    let t0 = Instant::now();
    coalescer.offer("a", own("s", PushEventKind::NeedsInput));
    coalescer.drain(t0, |_| true);
    coalescer.offer("a", own("s", PushEventKind::NeedsInput));
    coalescer.offer("b", own("s", PushEventKind::NeedsInput));
    let out = coalescer.drain(t0 + Duration::from_secs(1), |_| true);
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].0, "b");
}

#[test]
fn watch_deserializes_with_defaults() {
    let watch: PushWatch = serde_json::from_str(r#"{"sessionIds":["x"]}"#).unwrap();
    assert_eq!(watch.scope, WatchScope::Watched);
    assert_eq!(watch.session_ids, vec!["x".to_string()]);
    let all: PushWatch = serde_json::from_str(r#"{"scope":"all"}"#).unwrap();
    assert_eq!(all.scope, WatchScope::All);
}

#[test]
fn blocked_chats_only_wait_for_the_short_cooldown() {
    let mut coalescer = Coalescer::new();
    let t0 = Instant::now();
    let approval = |id: &str| chat(id, PushEventKind::NeedsApproval);
    coalescer.offer("phone", own("a", PushEventKind::TurnFinished));
    coalescer.drain(t0, |_| true);
    coalescer.offer("phone", own("b", PushEventKind::TurnFinished));
    coalescer.offer("phone", approval("c1"));
    let soon = t0 + BLOCKED_CHAT_COOLDOWN - Duration::from_secs(1);
    assert!(coalescer.drain(soon, |_| true).is_empty());
    // 短冷却一过只放行对话，终端的继续攒
    let t1 = t0 + BLOCKED_CHAT_COOLDOWN;
    assert_eq!(
        coalescer.drain(t1, |_| true),
        vec![("phone".to_string(), Outgoing::Single(approval("c1")))]
    );
    // 两条对话提醒之间也隔着短冷却，期间来的合成一条
    coalescer.offer("phone", approval("c2"));
    coalescer.offer("phone", approval("c3"));
    assert!(coalescer
        .drain(t1 + Duration::from_secs(3), |_| true)
        .is_empty());
    assert_eq!(
        coalescer.drain(t1 + BLOCKED_CHAT_COOLDOWN, |_| true),
        vec![(
            "phone".to_string(),
            Outgoing::Summary {
                lead: approval("c2"),
                sessions: 2
            }
        )]
    );
    // 整体冷却从第一条算起，没被对话提醒推后
    assert_eq!(
        coalescer.drain(t0 + DEVICE_COOLDOWN, |_| true),
        vec![(
            "phone".to_string(),
            Outgoing::Single(own("b", PushEventKind::TurnFinished))
        )]
    );
}

#[test]
fn queued_waiting_alerts_are_dropped_once_handled() {
    let mut coalescer = Coalescer::new();
    let t0 = Instant::now();
    coalescer.offer("phone", own("a", PushEventKind::TurnFinished));
    coalescer.drain(t0, |_| true);
    coalescer.offer("phone", chat("c", PushEventKind::NeedsApproval));
    coalescer.offer("phone", own("t", PushEventKind::NeedsInput));
    coalescer.offer("phone", own("b", PushEventKind::TurnFinished));
    assert_eq!(
        coalescer.drain(t0 + DEVICE_COOLDOWN, |_| false),
        vec![(
            "phone".to_string(),
            Outgoing::Summary {
                lead: own("t", PushEventKind::NeedsInput),
                sessions: 2
            }
        )],
        "only chats are re-checked; a terminal still waiting must not be lost"
    );
}
