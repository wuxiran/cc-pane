use super::*;

#[test]
fn ticket_binds_device_term_expiry_stage_and_version() {
    let device = DeviceTokenRecord {
        paired: true,
        id: "a".into(),
        name: "shared".into(),
        hint: String::new(),
        token_sha256: "digest".into(),
        created_at: String::new(),
        expires_at: None,
    };
    let proof = device.workflow_approval_proof("bridge", true, 1, b"decision");
    assert_ne!(
        proof,
        device.workflow_approval_proof("other", true, 1, b"decision")
    );
    assert_ne!(
        proof,
        device.workflow_approval_proof("bridge", false, 1, b"decision")
    );
    assert_ne!(
        proof,
        device.workflow_approval_proof("bridge", true, 2, b"decision")
    );
    assert_ne!(
        proof,
        device.workflow_approval_proof("bridge", true, 1, b"changed")
    );
    let fence = LeaseFence {
        owner_id: "owner".into(),
        epoch: 1,
    };
    let issuer = Issuer {
        bridge: "bridge",
        device: &device,
        fence: &fence,
    };
    let target = WorkflowApprovalTarget {
        workflow_id: "wf".into(),
        stage_key: "one".into(),
        stage_index: 0,
        workflow_updated_at: "t1".into(),
    };
    let ticket = issuer.ticket(&target, LIFETIME_MS);
    assert!(issuer.valid(&target, &ticket, 0));
    assert!(!issuer.valid(&target, &ticket, LIFETIME_MS));
    assert!(!issuer.valid(&target, &ticket, -1));
    let other = DeviceTokenRecord {
        id: "b".into(),
        ..device.clone()
    };
    let next = LeaseFence {
        epoch: 2,
        ..fence.clone()
    };
    assert!(!Issuer {
        device: &other,
        ..issuer
    }
    .valid(&target, &ticket, 1));
    assert!(!Issuer {
        fence: &next,
        ..issuer
    }
    .valid(&target, &ticket, 1));
    assert!(!Issuer {
        bridge: "rotated",
        ..issuer
    }
    .valid(&target, &ticket, 1));
    for changed in [
        WorkflowApprovalTarget {
            workflow_id: "other".into(),
            ..target.clone()
        },
        WorkflowApprovalTarget {
            stage_key: "two".into(),
            ..target.clone()
        },
        WorkflowApprovalTarget {
            stage_index: 1,
            ..target.clone()
        },
        WorkflowApprovalTarget {
            workflow_updated_at: "t2".into(),
            ..target.clone()
        },
    ] {
        assert!(!issuer.valid(&changed, &ticket, 1));
    }
}

#[test]
fn a_remote_request_cannot_override_launch_options_or_omit_the_ticket() {
    let mut request =
        json!({"workflowId":"wf","stageIndex":0,"stageKey":"s","workflowUpdatedAt":"t"});
    assert!(serde_json::from_value::<Approval>(request.clone()).is_err());
    request["approvalId"] = json!("ticket");
    assert!(serde_json::from_value::<Approval>(request.clone()).is_ok());
    request["permissionMode"] = json!("override");
    assert!(serde_json::from_value::<Approval>(request).is_err());
}
