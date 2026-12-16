use super::*;

#[tokio::test]
async fn claim_lost_is_forwarded_to_session_subscribers() {
    let emitter = WsEmitter::new();
    let mut rx = emitter.subscribe("s1");
    let mut other = emitter.subscribe("s2");
    emitter
        .emit(
            "terminal-claim-lost",
            serde_json::json!({ "sessionId": "s1" }),
        )
        .unwrap();
    assert_eq!(rx.recv().await.unwrap(), r#"{"type":"claim-lost"}"#);
    assert!(other.try_recv().is_err());
}
