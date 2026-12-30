use super::*;

fn form() -> Value {
    json!({"mode":"form","message":"Choose a behavior","requestedSchema":{"type":"object","properties":{
        "choice":{"type":"string","oneOf":[{"const":"automatic","title":"Automatic"},{"const":"None of the above","title":"Other"}]},
        "choice_note":{"type":"string","_meta":{"codex":{"questionId":"choice","role":"user_note"}}}
    },"required":["choice"]}})
}

#[test]
fn forwards_exact_choice_and_free_text_properties() {
    let answer = json!({"action":"accept","content":{"choice":"None of the above","choice_note":"截图后让我补充说明"}});
    assert_eq!(validate_response(&form(), answer.clone()).unwrap(), answer);
    for invalid in [
        json!({"action":"accept","content":{}}),
        json!({"action":"accept","content":{"choice":"invented"}}),
        json!({"action":"accept","content":{"choice":"automatic","foreign":"x"}}),
    ] {
        assert!(validate_response(&form(), invalid).is_err());
    }
}

#[test]
fn validates_types_constraints_and_skip_without_answers() {
    assert_eq!(
        validate_response(&form(), json!({"action":"decline"})).unwrap(),
        json!({"action":"decline"})
    );
    assert!(valid_value(&json!({"type":"boolean"}), &json!(false)));
    assert!(!valid_value(&json!({"type":"integer"}), &json!(1.5)));
    assert!(!valid_value(
        &json!({"type":"number","maximum":2}),
        &json!(3)
    ));
    assert!(!valid_value(
        &json!({"type":"array","items":{"enum":["a"]}}),
        &json!(["a", "a"])
    ));
    assert!(!valid_value(
        &json!({"type":"string","minLength":3}),
        &json!("好")
    ));
}

#[tokio::test]
async fn failed_write_preserves_question_and_success_is_exactly_once() {
    let pending = PendingElicitations::default();
    assert!(pending
        .register("s1".into(), json!("one"), form(), |_| async {
            unreachable!()
        })
        .await
        .unwrap());
    assert!(pending
        .respond("s1", json!({"action":"decline"}), |_, _| async {
            Err(invalid_answer("broken pipe"))
        })
        .await
        .is_err());
    pending
        .respond("s1", json!({"action":"decline"}), |id, answer| async move {
            assert_eq!(id, "one");
            assert_eq!(answer["action"], "decline");
            Ok(())
        })
        .await
        .unwrap();
    assert!(pending
        .respond("s1", json!({"action":"decline"}), |_, _| async {
            unreachable!()
        })
        .await
        .is_err());
}

#[tokio::test]
async fn cancellation_fences_late_questions_and_admits_the_next_turn() {
    let pending = PendingElicitations::default();
    pending.cancel_all(|_| async { Ok(()) }).await;
    assert!(!pending
        .register("s1".into(), json!(1), form(), |id| async move {
            assert_eq!(id, 1);
            Ok(())
        })
        .await
        .unwrap());
    pending.begin_turn().await;
    assert!(pending
        .register("s2".into(), json!(2), form(), |_| async { unreachable!() })
        .await
        .unwrap());
    assert_eq!(pending.pending_count().await, 1);
    assert_eq!(
        pending.cancel_request(&json!(2)).await,
        Some("s2".to_string())
    );
    assert_eq!(pending.pending_count().await, 0);
    assert!(pending
        .respond("s2", json!({"action":"decline"}), |_, _| async {
            unreachable!()
        })
        .await
        .is_err());
}
#[test]
fn unsupported_constraints_cannot_be_silently_accepted() {
    for field in [
        json!({"type":"number","multipleOf":2}),
        json!({"type":"string","const":"fixed"}),
        json!({"type":"string","oneOf":[{"const":"a"}],"enum":["b"]}),
    ] {
        assert!(!supported_field(&field));
    }
    assert!(!supported_schema(
        &json!({"type":"object","properties":{},"required":["missing"]})
    ));
}

#[tokio::test]
async fn answer_and_cancellation_write_exactly_one_response() {
    let pending = Arc::new(PendingElicitations::default());
    pending
        .register("q1".into(), json!(1), form(), |_| async { unreachable!() })
        .await
        .unwrap();
    let (started, writing) = oneshot::channel();
    let (finish, finished) = oneshot::channel();
    let replies = Arc::new(AtomicU64::new(0));
    let task_pending = pending.clone();
    let task_replies = replies.clone();
    let selected = tokio::spawn(async move {
        task_pending
            .respond("q1", json!({"action":"decline"}), |_, _| async move {
                started.send(()).unwrap();
                finished.await.unwrap();
                task_replies.fetch_add(1, Ordering::SeqCst);
                Ok(())
            })
            .await
    });
    writing.await.unwrap();
    let task_pending = pending.clone();
    let task_replies = replies.clone();
    let cancelled = tokio::spawn(async move {
        task_pending
            .cancel_all(|_| {
                let replies = task_replies.clone();
                async move {
                    replies.fetch_add(1, Ordering::SeqCst);
                    Ok(())
                }
            })
            .await
    });
    finish.send(()).unwrap();
    selected.await.unwrap().unwrap();
    assert!(cancelled.await.unwrap().is_empty());
    assert_eq!(replies.load(Ordering::SeqCst), 1);
}
