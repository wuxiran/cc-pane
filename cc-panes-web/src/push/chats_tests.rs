use super::*;

fn row(status: &str, permissions: usize, questions: usize) -> ChatRow {
    ChatRow {
        chat_id: "c".into(),
        engine_id: "claude".into(),
        cwd: "/work/cc-pane/".into(),
        acp_session_id: Some("acp-1".into()),
        status: status.into(),
        pending_permissions: permissions,
        pending_questions: questions,
        ..ChatRow::default()
    }
}

/// 按（秒，快照）依次喂，返回每一步的事件。
fn run(steps: &[(u64, Vec<ChatRow>)]) -> Vec<Vec<PushEventKind>> {
    let base = Instant::now();
    let mut tracker = ChatTracker::default();
    steps
        .iter()
        .map(|(secs, rows)| {
            tracker
                .observe(base + Duration::from_secs(*secs), rows)
                .into_iter()
                .map(|(_, kind)| kind)
                .collect()
        })
        .collect()
}

#[test]
fn first_sighting_is_baseline_only() {
    assert_eq!(
        run(&[
            (0, vec![row("generating", 1, 1)]),
            (3, vec![row("generating", 1, 1)]),
        ]),
        [vec![], vec![]]
    );
    assert_eq!(
        run(&[
            (0, vec![row("failed", 0, 0)]),
            (3, vec![row("exited", 0, 0)])
        ]),
        [vec![], vec![]]
    );
}

#[test]
fn waiting_fires_only_when_the_pending_total_goes_up() {
    assert_eq!(
        run(&[
            (0, vec![row("generating", 0, 0)]),
            (3, vec![row("generating", 1, 0)]),
            (6, vec![row("generating", 1, 0)]),
            (9, vec![row("generating", 1, 1)]),
            (12, vec![row("generating", 0, 1)]),
            (15, vec![row("generating", 0, 0)]),
            (18, vec![row("generating", 0, 1)]),
        ]),
        [
            vec![],
            vec![PushEventKind::NeedsApproval],
            vec![],
            vec![PushEventKind::NeedsApproval],
            vec![],
            vec![],
            vec![PushEventKind::NeedsAnswer],
        ]
    );
}

#[test]
fn finished_needs_a_long_enough_turn() {
    assert_eq!(
        run(&[
            (0, vec![row("ready", 0, 0)]),
            (3, vec![row("generating", 0, 0)]),
            (6, vec![row("ready", 0, 0)]),
            (9, vec![row("generating", 0, 0)]),
            (30, vec![row("generating", 0, 0)]),
            (39, vec![row("ready", 0, 0)]),
            (42, vec![row("ready", 0, 0)]),
        ]),
        [
            vec![],
            vec![],
            vec![],
            vec![],
            vec![],
            vec![PushEventKind::TurnFinished],
            vec![],
        ]
    );
}

#[test]
fn ending_is_reported_once_and_wins_over_pending() {
    assert_eq!(
        run(&[
            (0, vec![row("generating", 0, 0)]),
            (3, vec![row("failed", 1, 0)]),
            (6, vec![row("exited", 0, 0)]),
        ]),
        [vec![], vec![PushEventKind::Failed], vec![]]
    );
    assert_eq!(
        run(&[
            (0, vec![row("ready", 0, 0)]),
            (3, vec![row("exited", 0, 0)])
        ]),
        [vec![], vec![PushEventKind::Exited(None)]]
    );
}

#[test]
fn absence_is_not_an_exit_and_short_gaps_keep_the_baseline() {
    assert_eq!(
        run(&[
            (0, vec![row("generating", 0, 0)]),
            (3, vec![]),
            (6, vec![row("generating", 1, 0)]),
            // 断档超过 MAX_GAP：重新记基线
            (100, vec![row("generating", 2, 0)]),
            (103, vec![row("generating", 3, 0)]),
        ]),
        [
            vec![],
            vec![],
            vec![PushEventKind::NeedsApproval],
            vec![],
            vec![PushEventKind::NeedsApproval],
        ]
    );
}

#[test]
fn title_falls_back_to_the_project_folder() {
    let title = |row: &ChatRow| {
        candidate(row, PushEventKind::NeedsApproval, "Claude")
            .chat
            .unwrap()
            .title
    };
    let mut chat = row("ready", 0, 0);
    assert_eq!(title(&chat), "cc-pane · Claude");
    chat.title = Some(" 修推送 ".into());
    assert_eq!(title(&chat), "修推送 · Claude");
    chat.title = Some(" ".into());
    chat.cwd = r"C:\work\demo".into();
    assert_eq!(title(&chat), "demo · Claude");
}

#[test]
fn rows_from_older_desktops_parse_without_questions() {
    let rows: Vec<ChatRow> = serde_json::from_str(
        r#"[{"chatId":"c","engineId":"claude","status":"ready","lastSeq":3,"origin":"desktop","pendingPermissions":2,"updatedAt":1}]"#,
    )
    .unwrap();
    assert_eq!(rows[0].pending_permissions, 2);
    assert_eq!(rows[0].pending_questions, 0);
}
