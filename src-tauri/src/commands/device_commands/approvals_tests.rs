use super::*;
use serde_json::json;

fn decision() -> Decision {
    serde_json::from_value(json!({
        "workflowId":"workflow", "stageKey":"verify", "stageIndex":1,
        "workflowUpdatedAt":"2026-02-18T03:21:42.987654321Z", "approvalId":"fixture"
    }))
    .unwrap()
}

#[tokio::test]
async fn only_paired_requests_use_the_two_fixed_routes_and_exact_version() {
    let mut endpoint = DeviceEndpoint {
        device_id: "device".into(),
        name: "Box".into(),
        base_url: "http://127.0.0.1:1/".into(),
        token: None,
    };
    assert!(request(&endpoint, None).is_err());
    endpoint.token = Some("ccp_dev_fixture".into());
    let get = request(&endpoint, None).unwrap().build().unwrap();
    assert_eq!(get.method(), reqwest::Method::GET);
    assert_eq!(get.url().path(), LIST);
    let post = request(&endpoint, Some(&decision()))
        .unwrap()
        .build()
        .unwrap();
    assert_eq!(post.method(), reqwest::Method::POST);
    assert_eq!(post.url().path(), APPROVE);
    assert!(post.headers().contains_key(reqwest::header::AUTHORIZATION));
    let body: serde_json::Value =
        serde_json::from_slice(post.body().unwrap().as_bytes().unwrap()).unwrap();
    assert_eq!(body, serde_json::to_value(decision()).unwrap());
    assert_eq!(body["workflowUpdatedAt"], "2026-02-18T03:21:42.987654321Z");
    let mut extra = body;
    extra["force"] = true.into();
    assert!(serde_json::from_value::<Decision>(extra).is_err());
}

#[test]
fn missing_confirmation_or_ticket_never_authorizes_a_request() {
    let mut row = decision();
    assert!(validate_decision(&row, true).is_ok());
    assert!(validate_decision(&row, false).is_err());
    row.approval_id.clear();
    assert!(validate_decision(&row, true).is_err());
}

#[test]
fn require_a_matching_success_and_distinguish_disabled_from_stale() {
    let mut receipt = Receipt {
        workflow_id: "workflow".into(),
        stage_index: 1,
        stage_key: "verify".into(),
        approved: true,
        changed: false,
    };
    receipt = check_receipt(&decision(), receipt).unwrap();
    assert!(!receipt.changed);
    receipt.stage_index += 1;
    assert!(check_receipt(&decision(), receipt).is_err());
    assert_eq!(
        rejected(403, Some("REMOTE_APPROVAL_DISABLED")).code(),
        Some("REMOTE_APPROVAL_DISABLED")
    );
    assert_eq!(rejected(409, None).code(), Some("APPROVAL_STALE"));
    assert_eq!(rejected(401, None).code(), Some("DEVICE_TOKEN_REQUIRED"));
}
