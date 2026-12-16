use super::*;
use std::time::Duration;

#[tokio::test(flavor = "current_thread")]
async fn waiting_for_credentials_does_not_block_the_async_caller() {
    let caller_thread = std::thread::current().id();
    let (started, ready) = tokio::sync::oneshot::channel();
    let (release, waiting) = std::sync::mpsc::channel();
    let lookup = run_ssh_machine_task(move || {
        let worker_thread = std::thread::current().id();
        started.send(worker_thread).unwrap();
        // Bounded wait makes a regression fail instead of hanging the test.
        waiting.recv_timeout(Duration::from_secs(2))?;
        Ok(worker_thread)
    });
    let progress = async {
        let worker_thread = tokio::time::timeout(Duration::from_secs(1), ready)
            .await
            .unwrap()
            .unwrap();
        assert_ne!(caller_thread, worker_thread);
        release.send(()).unwrap();
    };
    let (result, ()) = tokio::join!(lookup, progress);
    assert_ne!(result.unwrap(), caller_thread);
}

#[tokio::test]
async fn credential_failures_are_returned_to_the_caller() {
    let error = run_ssh_machine_task::<(), _>(|| anyhow::bail!("credential access denied"))
        .await
        .unwrap_err();
    assert!(error.to_string().contains("credential access denied"));
}
