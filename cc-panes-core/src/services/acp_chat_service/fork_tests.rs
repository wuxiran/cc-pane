use super::*;
#[test]
fn capability_is_explicit_and_child_identity_is_required() {
    assert!(supports_fork(Some(
        &json!({"sessionCapabilities":{"fork":{}}})
    )));
    for value in [
        json!({"loadSession":true}),
        json!({"sessionCapabilities":{"fork":null}}),
    ] {
        assert!(!supports_fork(Some(&value)));
    }
    assert_eq!(
        fork_id("parent", &json!({"sessionId":"child"})).unwrap(),
        "child"
    );
    for value in [
        json!({}),
        json!({"sessionId":"parent"}),
        json!({"sessionId":" PARENT "}),
        json!({"sessionId":" "}),
    ] {
        assert!(fork_id("parent", &value).is_err());
    }
}
#[tokio::test]
async fn native_request_carries_source_and_destination_and_never_falls_back() {
    let capability = json!({"sessionCapabilities":{"fork":{}}});
    let result = request_fork(
        "parent",
        Some(&capability),
        "/new/worktree",
        &[],
        |params| async move {
            assert_eq!(
                params,
                json!({"sessionId":"parent", "cwd":"/new/worktree", "mcpServers":[]})
            );
            Ok(json!({"sessionId":"child"}))
        },
    )
    .await
    .unwrap();
    assert_eq!(result.0, "child");
    assert!(request_fork("parent", None, "/cwd", &[], |_| async {
        panic!("must not call unsupported agent")
    })
    .await
    .is_err());
    let error = request_fork("parent", Some(&capability), "/cwd", &[], |_| async {
        Err(AppError::from("source missing"))
    })
    .await
    .unwrap_err();
    assert!(error.to_string().contains("source missing"));
}
