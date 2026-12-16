use super::*;

#[tokio::test(flavor = "current_thread")]
async fn slow_context_reads_do_not_block_command_dispatch() {
    let (started_tx, started_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let query = tokio::spawn(run_usage_blocking(move || {
        let _ = started_tx.send(());
        release_rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .map_err(|error| AppError::from(error.to_string()))?;
        Ok(7)
    }));
    started_rx.await.expect("blocking reader started");
    assert!(
        !query.is_finished(),
        "dispatch must run while the filesystem read is still blocked"
    );
    release_tx.send(()).expect("release reader");
    assert_eq!(query.await.unwrap().unwrap(), 7);
}

#[tokio::test]
async fn usage_query_errors_are_preserved() {
    let error = run_usage_blocking(|| Err::<(), _>(AppError::from("test read failed")))
        .await
        .expect_err("failed query");
    assert!(error.to_string().contains("test read failed"));
}
