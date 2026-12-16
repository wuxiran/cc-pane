use super::*;

#[tokio::test]
async fn noninteractive_requests_never_grant_permissions() {
    for method in [
        "item/commandExecution/requestApproval",
        "item/fileChange/requestApproval",
    ] {
        let (reply, denied) = respond(method, &json!({"command":"rm -rf /"}), false).await;
        assert_eq!(reply.unwrap(), json!({"decision":"decline"}));
        assert!(denied);
    }
    let (reply, denied) = respond(
        "item/permissions/requestApproval",
        &json!({"permissions":{"network":{"enabled":true}}}),
        false,
    )
    .await;
    assert_eq!(reply.unwrap(), json!({"permissions":{},"scope":"turn"}));
    assert!(denied);
}

#[tokio::test]
async fn piped_questions_do_not_fabricate_answers() {
    let (reply, denied) = respond(
        "item/tool/requestUserInput",
        &json!({
            "questions":[{"id":"q1","question":"Delete data?","options":[{"label":"Yes"}]}]
        }),
        false,
    )
    .await;
    assert_eq!(reply.unwrap(), json!({"answers":{"q1":{"answers":[]}}}));
    assert!(denied);
    assert_eq!(
        respond("unrecognized/request", &json!({}), false).await,
        (None, true)
    );
}

#[test]
fn numbered_answers_send_option_labels_and_preserve_free_text() {
    let options = vec![json!({"label":"Keep"}), json!({"label":"Replace"})];
    assert_eq!(option_answer("2", Some(&options)), "Replace");
    assert_eq!(option_answer("0", Some(&options)), "0");
    assert_eq!(option_answer("my choice", Some(&options)), "my choice");
}
