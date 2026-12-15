//! Paired workflow approvals execute on the active host, including when no
//! desktop is attached. The Web companion attests the paired identity. A
//! separate ticket pins the exact workflow stage the operator reviewed.
use super::{verify_token, AppState};
use axum::{
    body::Bytes,
    extract::State,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use cc_panes_core::{
    models::{
        orchestration_lease::LeaseFence,
        workflow::{PendingWorkflowApproval, WorkflowApprovalTarget},
    },
    services::{
        device_token_service::{constant_time_eq, sha256_hex},
        mesh_proof::hmac_sha256_hex,
        task_queue_worker::active_lease,
        DeviceTokenRecord,
    },
};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::json;

const LIFETIME_MS: i64 = 120_000;
const PROOF_LIFETIME_MS: i64 = 10_000;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    #[serde(flatten)]
    pending: PendingWorkflowApproval,
    approval_id: String,
    expires_at_ms: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Approval {
    workflow_id: String,
    stage_key: String,
    stage_index: u32,
    workflow_updated_at: String,
    approval_id: String,
}

fn error(status: StatusCode, code: &str) -> Response {
    (status, Json(json!({"code":code}))).into_response()
}

fn unavailable() -> Response {
    error(StatusCode::SERVICE_UNAVAILABLE, "ORCHESTRATOR_HANDOVER")
}

fn stale() -> Response {
    error(StatusCode::CONFLICT, "APPROVAL_STALE")
}

fn invalid() -> Response {
    error(StatusCode::BAD_REQUEST, "INVALID_APPROVAL")
}

fn paired_device(
    state: &AppState,
    headers: &HeaderMap,
    bridge: &str,
    payload: Option<&[u8]>,
) -> Option<DeviceTokenRecord> {
    let proof = headers.get("x-ccpanes-approval")?.to_str().ok()?;
    let mut fields = proof.splitn(3, '.');
    let id = fields.next()?;
    let at: i64 = fields.next()?.parse().ok()?;
    let mac = fields.next()?;
    let now = Utc::now();
    if !(0..PROOF_LIFETIME_MS).contains(&now.timestamp_millis().saturating_sub(at)) {
        return None;
    }
    let record = state
        .late_services
        .device_tokens
        .get()?
        .current_workflow_approver(id)?;
    let expected =
        record.workflow_approval_proof(bridge, payload.is_some(), at, payload.unwrap_or_default());
    constant_time_eq(expected.as_bytes(), mac.as_bytes()).then_some(record)
}

struct Issuer<'a> {
    bridge: &'a str,
    device: &'a DeviceTokenRecord,
    fence: &'a LeaseFence,
}

impl Issuer<'_> {
    fn ticket(&self, target: &WorkflowApprovalTarget, expires: i64) -> String {
        // Canonical tuple so that untrusted workflow and stage keys cannot
        // shift field boundaries. The signature never appears in approved_via.
        let data = serde_json::to_vec(&(
            "ccpanes-workflow-ticket/v1",
            &self.device.id,
            &self.device.token_sha256,
            &self.fence.owner_id,
            self.fence.epoch,
            target,
            expires,
        ))
        .expect("strings and integers are serializable");
        format!("{expires}.{}", hmac_sha256_hex(self.bridge, &data))
    }

    fn valid(&self, target: &WorkflowApprovalTarget, ticket: &str, now: i64) -> bool {
        let Some(expires) = ticket
            .split_once('.')
            .and_then(|(at, _)| at.parse::<i64>().ok())
        else {
            return false;
        };
        (1..=LIFETIME_MS).contains(&expires.saturating_sub(now))
            && constant_time_eq(ticket.as_bytes(), self.ticket(target, expires).as_bytes())
    }
}

pub(super) async fn list(State(state): State<AppState>, headers: HeaderMap) -> Response {
    handle(state, headers, None).await
}

pub(super) async fn approve(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    handle(state, headers, Some(body)).await
}

async fn handle(state: AppState, headers: HeaderMap, payload: Option<Bytes>) -> Response {
    let bridge = state.bridge_token.current();
    if bridge.is_empty() || bridge == state.token.current() || !verify_token(&headers, &bridge) {
        return error(StatusCode::UNAUTHORIZED, "BRIDGE_TOKEN_REQUIRED");
    }
    if payload.as_ref().is_some_and(|body| body.len() > 16 * 1024) {
        return invalid();
    }
    tokio::task::spawn_blocking(move || {
        let Some(device) = paired_device(&state, &headers, &bridge, payload.as_deref()) else {
            return error(StatusCode::FORBIDDEN, "DEVICE_TOKEN_REQUIRED");
        };
        if !state.settings_service.remote_approval_enabled() {
            return error(StatusCode::FORBIDDEN, "REMOTE_APPROVAL_DISABLED");
        }
        let Some(service) = state.late_services.workflow.get().filter(|s| s.may_drive()) else {
            return unavailable();
        };
        let Some(fence) = service.lease().and_then(|l| l.service.fence()) else {
            return unavailable();
        };
        let live = state
            .late_services
            .orchestration_lease
            .get()
            .and_then(|r| active_lease(&r));
        if !live.is_some_and(|row| {
            row.epoch == fence.epoch && row.owner_id.as_ref() == Some(&fence.owner_id)
        }) {
            return unavailable();
        }
        let issuer = Issuer {
            bridge: &bridge,
            device: &device,
            fence: &fence,
        };
        let Some(body) = payload else {
            let Ok(pending) = service.pending_approvals() else {
                return unavailable();
            };
            // A writer can have delayed the list past a device revocation,
            // bridge rotation or shutdown of the remote approval control.
            if !state.settings_service.remote_approval_enabled()
                || state.bridge_token.current() != bridge
                || paired_device(&state, &headers, &bridge, None).as_ref() != Some(&device)
            {
                return error(StatusCode::FORBIDDEN, "DEVICE_APPROVAL_FORBIDDEN");
            }
            let expires = Utc::now().timestamp_millis() + LIFETIME_MS;
            let approvals: Vec<_> = pending
                .into_iter()
                .map(|pending| Entry {
                    approval_id: issuer.ticket(&pending.target, expires),
                    pending,
                    expires_at_ms: expires,
                })
                .collect();
            return Json(json!({"approvals":approvals})).into_response();
        };
        let Ok(request) = serde_json::from_slice::<Approval>(&body) else {
            return invalid();
        };
        let target = WorkflowApprovalTarget {
            workflow_id: request.workflow_id,
            stage_key: request.stage_key,
            stage_index: request.stage_index,
            workflow_updated_at: request.workflow_updated_at,
        };
        let fresh = || issuer.valid(&target, &request.approval_id, Utc::now().timestamp_millis());
        if !fresh() {
            return stale();
        }
        let via = format!("device:{}:{}", device.id, sha256_hex(&request.approval_id));
        let result = service.approve_current_stage(&target, &fence, &via, || {
            // Authorize again *after* waiting for the SQLite writer. A revoke,
            // term rotation or expiry during contention must fail closed.
            state.bridge_token.current() == bridge
                && state.settings_service.remote_approval_enabled()
                && paired_device(&state, &headers, &bridge, Some(&body)).as_ref() == Some(&device)
                && fresh()
        });
        match result {
            Ok(Some(changed)) => Json(json!({
                "workflowId":target.workflow_id,"stageKey":target.stage_key,
                "stageIndex":target.stage_index,"approved":true,"changed":changed
            }))
            .into_response(),
            Ok(None) => stale(),
            Err(_) => unavailable(),
        }
    })
    .await
    .unwrap_or_else(|_| unavailable())
}

#[cfg(test)]
mod tests {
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
}
