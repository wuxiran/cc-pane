//! 地址择优：存活探测、令牌持有证明、候选排序。

use std::time::Duration;

use serde_json::Value;

use crate::models::{MeshAddressSource, MeshPeerRecord};

const HEALTH_TIMEOUT: Duration = Duration::from_millis(1500);

/// 探测必须新建连接：断网恢复后，池里的死连接会让活着的设备被误判成离线。
fn probe_client() -> &'static reqwest::Client {
    static CLIENT: std::sync::OnceLock<reqwest::Client> = std::sync::OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .no_proxy()
            .pool_max_idle_per_host(0)
            .build()
            .unwrap_or_default()
    })
}

/// 免鉴权存活探针。
pub async fn health_ok(base_url: &str) -> bool {
    let request = probe_client()
        .get(format!("{base_url}/api/health"))
        .timeout(HEALTH_TIMEOUT);
    match request.send().await {
        Ok(response) => response
            .json::<Value>()
            .await
            .is_ok_and(|v| v.get("ok").and_then(Value::as_bool) == Some(true)),
        Err(_) => false,
    }
}

/// 持有证明的结果（[`crate::services::mesh_proof`]）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProofOutcome {
    /// 对端证明了它签发过这枚令牌。
    Verified,
    /// 对端在线但不认识 challenge 接口（旧版本）：只有手填地址才发令牌。
    Unsupported,
    /// 连不上 / 证明不对 / 对端不认识这枚令牌：绝不发令牌。
    Failed,
}

/// 向 `base_url` 要一次持有证明。
pub async fn prove_possession(base_url: &str, token: &str) -> ProofOutcome {
    use crate::services::mesh_proof::{expected_proof, proof_matches};
    let nonce = uuid::Uuid::new_v4().simple().to_string();
    let (key_id, expected) = expected_proof(token, &nonce);
    let response = probe_client()
        .post(format!("{base_url}/api/device/challenge"))
        .timeout(HEALTH_TIMEOUT)
        .json(&serde_json::json!({"keyId": key_id, "nonce": nonce}))
        .send()
        .await;
    let Ok(response) = response else {
        return ProofOutcome::Failed;
    };
    let status = response.status();
    let body = response.json::<Value>().await.ok();
    classify_proof(status.as_u16(), body.as_ref(), &expected, proof_matches)
}

/// 纯判定（便于测试）：200 + 正确 proof = Verified；本协议的拒绝码 / 错误 proof =
/// Failed；其余（旧版本的 404 / 405 / SPA HTML）= Unsupported。
pub fn classify_proof(
    status: u16,
    body: Option<&Value>,
    expected: &str,
    matches: fn(&str, &str) -> bool,
) -> ProofOutcome {
    let proof = body.and_then(|b| b.get("proof")).and_then(Value::as_str);
    let code = body.and_then(|b| b.get("code")).and_then(Value::as_str);
    match (status, proof, code) {
        (200, Some(proof), _) if matches(expected, proof) => ProofOutcome::Verified,
        (200, Some(_), _) => ProofOutcome::Failed,
        (_, _, Some(code)) if code.starts_with("MESH_CHALLENGE") => ProofOutcome::Failed,
        (200 | 404 | 405, _, _) => ProofOutcome::Unsupported,
        _ => ProofOutcome::Failed,
    }
}

/// 这个地址能不能带着令牌去连：手填地址只要活着；自动发现的地址必须先过持有证明
/// （对端不支持 challenge 时宁可不连）。没有令牌就没有可泄露的东西，只看存活。
async fn address_usable(url: &str, source: Option<MeshAddressSource>, token: Option<&str>) -> bool {
    let trusted = source.is_some_and(|source| !source.requires_proof());
    match token {
        Some(token) if !trusted => prove_possession(url, token).await == ProofOutcome::Verified,
        _ => health_ok(url).await,
    }
}

/// 挑一个能安全连上的地址：先试上次成功的，再并发试其余，按探测顺序取胜者。
pub async fn pick_reachable(record: &MeshPeerRecord, token: Option<&str>) -> Option<String> {
    let order = record.probe_order();
    let first = order.first()?.clone();
    if address_usable(&first, record.source_of(&first), token).await {
        return Some(first);
    }
    let rest: Vec<String> = order.into_iter().skip(1).collect();
    let results = futures_util::future::join_all(
        rest.iter()
            .map(|url| address_usable(url, record.source_of(url), token)),
    )
    .await;
    rest.into_iter()
        .zip(results)
        .find_map(|(url, ok)| ok.then_some(url))
}
