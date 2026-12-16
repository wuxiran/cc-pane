use super::*;

fn ready_snapshot() -> AcpChatSnapshot {
    serde_json::from_value(
        json!({"chatId":"chat","engineId":"fake","phase":"ready","acpSessionId":"session"}),
    )
    .unwrap()
}

#[tokio::test]
async fn concurrent_turn_claims_admit_exactly_one_caller() {
    let snapshot = Arc::new(RwLock::new(ready_snapshot()));
    let barrier = Arc::new(tokio::sync::Barrier::new(24));
    let mut callers = tokio::task::JoinSet::new();
    for _ in 0..24 {
        let snapshot = snapshot.clone();
        let barrier = barrier.clone();
        callers.spawn(async move {
            barrier.wait().await;
            claim_ready_turn(&snapshot).await
        });
    }
    let mut accepted = 0;
    while let Some(result) = callers.join_next().await {
        match result.unwrap() {
            Ok(id) => {
                assert_eq!(id, "session");
                accepted += 1;
            }
            Err(error) => assert_eq!(error.code(), Some("ACP_TURN_IN_PROGRESS")),
        }
    }
    assert_eq!(accepted, 1);
    assert_eq!(snapshot.read().await.phase, AcpChatPhase::Generating);
}

#[tokio::test]
async fn missing_session_identity_does_not_claim_the_turn() {
    let mut snapshot = ready_snapshot();
    snapshot.acp_session_id = None;
    let snapshot = RwLock::new(snapshot);
    assert!(claim_ready_turn(&snapshot).await.is_err());
    assert_eq!(snapshot.read().await.phase, AcpChatPhase::Ready);
}
