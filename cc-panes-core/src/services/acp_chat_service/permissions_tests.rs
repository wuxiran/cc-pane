use super::*;
use serde_json::json;
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};
use tokio::sync::oneshot;

#[tokio::test]
async fn failed_write_keeps_permission_for_retry() {
    let pending = PendingPermissions::default();
    pending.insert("srequest".into(), json!("request")).await;
    let error = pending
        .respond("srequest", |_, _| async {
            Err(AppError::coded("ACP_WRITE_FAILED", "fake broken pipe"))
        })
        .await
        .unwrap_err();
    assert_eq!(error.code(), Some("ACP_WRITE_FAILED"));
    pending
        .respond("srequest", |id, _| async move {
            assert_eq!(id, json!("request"));
            Ok(())
        })
        .await
        .unwrap();
    assert!(pending.requests.lock().await.is_empty());
}

#[tokio::test]
async fn concurrent_reply_and_cancel_send_exactly_one_outcome() {
    let pending = Arc::new(PendingPermissions::default());
    pending.insert("n1".into(), json!(1)).await;
    let writes = Arc::new(AtomicUsize::new(0));
    let (started, writing) = oneshot::channel();
    let (finish, finished) = oneshot::channel();
    let task_pending = pending.clone();
    let task_writes = writes.clone();
    let selected = tokio::spawn(async move {
        task_pending
            .respond("n1", |_, _| async move {
                started.send(()).unwrap();
                finished.await.unwrap();
                task_writes.fetch_add(1, Ordering::SeqCst);
                Ok(())
            })
            .await
    });
    writing.await.unwrap();
    let task_pending = pending.clone();
    let task_writes = writes.clone();
    let cancelled = tokio::spawn(async move {
        task_pending
            .cancel_all(|_| {
                let writes = task_writes.clone();
                async move {
                    writes.fetch_add(1, Ordering::SeqCst);
                    Ok(())
                }
            })
            .await
    });
    finish.send(()).unwrap();
    selected.await.unwrap().unwrap();
    assert!(cancelled.await.unwrap().is_empty());
    assert_eq!(writes.load(Ordering::SeqCst), 1);
    assert_eq!(
        pending
            .respond("n1", |_, _| async { Ok(()) })
            .await
            .unwrap_err()
            .code(),
        Some("ACP_PERMISSION_NOT_PENDING")
    );
}

#[tokio::test]
async fn cancelled_permission_cannot_be_selected_afterwards() {
    let pending = PendingPermissions::default();
    pending.insert("n2".into(), json!(2)).await;
    assert!(pending.cancel_all(|_| async { Ok(()) }).await.is_empty());
    assert_eq!(
        pending
            .respond("n2", |_, _| async { panic!("duplicate reply") })
            .await
            .unwrap_err()
            .code(),
        Some("ACP_PERMISSION_NOT_PENDING")
    );
}
#[tokio::test]
async fn tool_call_identity_is_only_reported_while_pending() {
    let pending = PendingPermissions::default();
    pending.insert("n7".into(), json!("n7")).await;
    pending.bind_tool_call("n7", Some("tool-1".into())).await;
    assert_eq!(
        pending.pending_tool_call("n7").await,
        Some(Some("tool-1".into()))
    );
    pending
        .respond("n7", |_, _| async { Ok(()) })
        .await
        .unwrap();
    assert_eq!(pending.pending_tool_call("n7").await, None);
    // 新回合清空：旧 toolCall 身份不会挂到同 key 的新请求上。
    pending.bind_tool_call("n8", Some("tool-2".into())).await;
    pending.begin_turn().await;
    pending.insert("n8".into(), json!("n8")).await;
    assert_eq!(pending.pending_tool_call("n8").await, Some(None));
}

#[tokio::test]
async fn cancellation_overrides_late_automatic_approval_until_next_turn() {
    let pending = PendingPermissions::default();
    assert!(pending.cancel_all(|_| async { Ok(()) }).await.is_empty());
    let selected = json!({"outcome":{"outcome":"selected","optionId":"allow"}});
    let resolution = pending
        .register(
            "late".into(),
            json!("late"),
            Some(selected.clone()),
            |id, outcome| async move {
                assert_eq!(id, "late");
                assert_eq!(outcome["outcome"]["outcome"], "cancelled");
                Ok(())
            },
        )
        .await
        .unwrap();
    assert_eq!(resolution, PermissionResolution::Cancelled);
    assert!(pending.requests.lock().await.is_empty());

    pending.begin_turn().await;
    let resolution = pending
        .register(
            "new".into(),
            json!("new"),
            Some(selected),
            |_, outcome| async move {
                assert_eq!(outcome["outcome"]["outcome"], "selected");
                Ok(())
            },
        )
        .await
        .unwrap();
    assert_eq!(resolution, PermissionResolution::Approved);
}

#[tokio::test]
async fn in_flight_registration_cannot_escape_the_cancel_sweep() {
    let pending = Arc::new(PendingPermissions::default());
    pending.insert("first".into(), json!("first")).await;
    let (entered, started) = oneshot::channel();
    let (complete, completed) = oneshot::channel();
    let cancelling = pending.clone();
    let task = tokio::spawn(async move {
        let mut entered = Some(entered);
        let mut completed = Some(completed);
        cancelling
            .cancel_all(|_| {
                let entered = entered.take().unwrap();
                let completed = completed.take().unwrap();
                async move {
                    entered.send(()).unwrap();
                    completed.await.unwrap();
                    Ok(())
                }
            })
            .await
    });
    started.await.unwrap();
    let late = pending.clone();
    let request = tokio::spawn(async move {
        late.register(
            "late".into(),
            json!("late"),
            None,
            |_, outcome| async move {
                assert_eq!(outcome["outcome"]["outcome"], "cancelled");
                Ok(())
            },
        )
        .await
    });
    complete.send(()).unwrap();
    assert!(task.await.unwrap().is_empty());
    assert_eq!(
        request.await.unwrap().unwrap(),
        PermissionResolution::Cancelled
    );
    assert!(pending.requests.lock().await.is_empty());
}

#[tokio::test]
async fn failed_cancellation_reply_cannot_later_be_retried_as_selected() {
    let pending = PendingPermissions::default();
    pending.insert("request".into(), json!("request")).await;
    assert_eq!(
        pending
            .cancel_all(|_| async {
                Err(AppError::coded(
                    "ACP_WRITE_FAILED",
                    "fake transient failure",
                ))
            })
            .await
            .len(),
        1
    );
    pending
        .respond("request", |_, cancelling| async move {
            assert!(cancelling, "manual retry must be forced to cancelled");
            Ok(())
        })
        .await
        .unwrap();
}
