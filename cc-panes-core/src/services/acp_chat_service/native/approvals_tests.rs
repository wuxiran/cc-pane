use super::*;
#[test]
fn approvals_never_offer_unadvertised_amendments_and_questions_are_separate() {
    let (kind, payload, _) = approval(
        "item/commandExecution/requestApproval",
        &json!({"availableDecisions":["decline",{"acceptWithExecpolicyAmendment":{}}]}),
    )
    .unwrap();
    let RequestKind::Approval { choices, .. } = kind else {
        panic!()
    };
    assert!(!choices.contains_key("accept"));
    assert_eq!(payload["options"].as_array().unwrap().len(), 1);
    let form=question_form(&json!({"questions":[{"id":"q","header":"Choice","question":"Which?","options":[{"label":"A"},{"label":"B"}]}]})).unwrap();
    assert!(
        elicitation::validate_response(&form, json!({"action":"accept","content":{"q":"C"}}))
            .is_err()
    );
    assert!(question_form(&json!({"questions":[{"id":"secret","isSecret":true}]})).is_err());
}
