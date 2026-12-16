//! Remote approvals are available only through the paired Web API.
//! Keep the device bearer in Rust and never log ticket values or response bodies.
use super::{AppError, AppResult, DeviceDirectory, DeviceEndpoint};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::{sync::Arc, time::Duration};

const LIST: &str = "/api/workflow-approvals";
const APPROVE: &str = "/api/workflow-approvals/approve";

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Pending {
    workflow_id: String,
    title: String,
    stage_key: String,
    stage_index: u32,
    task_count: u32,
    workflow_updated_at: String,
    approval_id: String,
    expires_at_ms: u64,
}

#[derive(Deserialize)]
struct List {
    approvals: Vec<Pending>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Decision {
    workflow_id: String,
    stage_key: String,
    stage_index: u32,
    // Preserve the exact server version including sub-second precision.
    workflow_updated_at: String,
    approval_id: String,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Receipt {
    workflow_id: String,
    stage_key: String,
    stage_index: u32,
    approved: bool,
    changed: bool,
}

fn unavailable() -> AppError {
    AppError::coded(
        "DEVICE_APPROVAL_UNAVAILABLE",
        "Cannot confirm the response from this device",
    )
}

fn rejected(status: u16, code: Option<&str>) -> AppError {
    let code = match (status, code) {
        (403, Some("REMOTE_APPROVAL_DISABLED")) => "REMOTE_APPROVAL_DISABLED",
        (401, _) | (403, Some("DEVICE_TOKEN_REQUIRED")) => "DEVICE_TOKEN_REQUIRED",
        (403, _) => "DEVICE_APPROVAL_FORBIDDEN",
        (404 | 405, _) => "DEVICE_APPROVAL_UNSUPPORTED",
        (400 | 409, _) => "APPROVAL_STALE",
        (503, Some("ORCHESTRATOR_HANDOVER")) => "ORCHESTRATOR_HANDOVER",
        (503, _) => "HOST_UNAVAILABLE",
        _ => return unavailable(),
    };
    AppError::coded(code, "Remote workflow approval request was refused")
}

fn request(
    endpoint: &DeviceEndpoint,
    decision: Option<&Decision>,
) -> AppResult<reqwest::RequestBuilder> {
    let token = endpoint
        .token
        .as_deref()
        .filter(|token| !token.trim().is_empty())
        .ok_or_else(|| rejected(401, None))?;
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(12))
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .build()
        .map_err(|_| unavailable())?;
    let base = endpoint.base_url.trim_end_matches('/');
    let request = match decision {
        Some(body) => client.post(format!("{base}{APPROVE}")).json(body),
        None => client.get(format!("{base}{LIST}")),
    };
    Ok(request.bearer_auth(token))
}

async fn send<T: DeserializeOwned>(
    directory: Arc<DeviceDirectory>,
    id: String,
    decision: Option<&Decision>,
) -> AppResult<T> {
    let endpoint = directory
        .endpoint_or_manual(&id)
        .await
        .map_err(|_| unavailable())?;
    let response = request(&endpoint, decision)?
        .send()
        .await
        .map_err(|_| unavailable())?;
    let status = response.status().as_u16();
    if status != 200 {
        let error = response.json::<serde_json::Value>().await.ok();
        return Err(rejected(
            status,
            error.as_ref().and_then(|e| e["code"].as_str()),
        ));
    }
    // Older Web bundles can return their index.html for an unknown GET route.
    if decision.is_none()
        && response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .is_some_and(|v| v.starts_with("text/html"))
    {
        return Err(rejected(404, None));
    }
    response.json().await.map_err(|_| unavailable())
}

pub(super) async fn list(directory: Arc<DeviceDirectory>, id: String) -> AppResult<Vec<Pending>> {
    Ok(send::<List>(directory, id, None).await?.approvals)
}

fn check_receipt(decision: &Decision, receipt: Receipt) -> AppResult<Receipt> {
    if !receipt.approved
        || receipt.workflow_id != decision.workflow_id
        || receipt.stage_key != decision.stage_key
        || receipt.stage_index != decision.stage_index
    {
        return Err(unavailable());
    }
    Ok(receipt)
}

fn validate_decision(decision: &Decision, confirmed: bool) -> AppResult<()> {
    if !confirmed
        || decision.approval_id.trim().is_empty()
        || decision.workflow_updated_at.trim().is_empty()
        || decision.workflow_id.trim().is_empty()
        || decision.stage_key.trim().is_empty()
    {
        return Err(AppError::coded(
            "INVALID_APPROVAL",
            "Select a pending stage and confirm approval",
        ));
    }
    Ok(())
}

pub(super) async fn approve(
    directory: Arc<DeviceDirectory>,
    id: String,
    decision: Decision,
    confirmed: bool,
) -> AppResult<Receipt> {
    validate_decision(&decision, confirmed)?;
    let receipt = send::<Receipt>(directory, id, Some(&decision)).await?;
    check_receipt(&decision, receipt)
}

#[cfg(test)]
mod tests {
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
}
