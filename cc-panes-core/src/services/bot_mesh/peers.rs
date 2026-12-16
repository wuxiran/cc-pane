//! 对端（已配对的其他 CC-Panes）：地址择优 + HTTP 调用（设备令牌）。
//!
//! 对端本体 = `DeviceService` 里的设备（docs/111，令牌在 keyring），组网附加信息
//! （地址候选 / 实例 id / 最近在线）在 `mesh_peers` 表。探测只在被调用时做
//! （列联系人 / 发消息），不起任何按对端的常驻轮询。

use std::sync::Arc;
use std::time::Duration;

use crate::models::{
    Device, DeviceConnection, DeviceEndpoint, DeviceSummary, MeshAddressSource, MeshPeerRecord,
};
use crate::repository::MeshPeerRepository;
use crate::services::DeviceService;
use serde::Serialize;
use serde_json::Value;

use crate::utils::{AppError, AppResult};

const HEALTH_TIMEOUT: Duration = Duration::from_millis(1500);
const CALL_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Debug, Clone)]
pub struct PeerEndpoint {
    pub device_id: String,
    pub name: String,
    pub base_url: String,
    pub token: Option<String>,
}

/// 「其他电脑」列表视图。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MeshPeerView {
    pub device_id: String,
    pub name: String,
    /// `direct` / `ssh`。
    pub kind: &'static str,
    pub target_label: String,
    pub has_token: bool,
    #[serde(flatten)]
    pub mesh: MeshPeerRecord,
}

#[derive(Debug)]
pub enum PeerHttpError {
    Unreachable(String),
    Unauthorized,
    /// 对端回了 `{code,message}` 的错误体（或别的非 2xx）。
    Status(u16, Option<String>, String),
}

impl PeerHttpError {
    pub fn into_app_error(self) -> AppError {
        match self {
            Self::Unreachable(message) => AppError::coded(
                "MESH_PEER_UNREACHABLE",
                format!("Peer is unreachable: {message}"),
            ),
            Self::Unauthorized => AppError::coded(
                "MESH_PEER_UNAUTHORIZED",
                "The other computer rejected the saved device token; pair again",
            ),
            Self::Status(status, code, message) => AppError::coded(
                code.as_deref().unwrap_or("MESH_PEER_ERROR"),
                format!("Peer answered HTTP {status}: {message}"),
            ),
        }
    }

    /// 对端在线但不支持组网（旧版本 / headless 服务端没有 orchestrator）。
    pub fn unsupported(&self) -> bool {
        matches!(self, Self::Status(404 | 405, _, _))
            || matches!(self, Self::Status(503, Some(code), _) if code == "ACP_HOST_UNAVAILABLE")
    }
}

/// 组网共用一个客户端（连接池复用）；超时按请求设。组网流量不走系统代理
/// （回环 / tailnet / 局域网都会被代理带偏）。
pub fn shared_client() -> &'static reqwest::Client {
    static CLIENT: std::sync::OnceLock<reqwest::Client> = std::sync::OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(3))
            .no_proxy()
            .build()
            .unwrap_or_default()
    })
}

async fn read_response(response: reqwest::Response) -> Result<Value, PeerHttpError> {
    let status = response.status();
    if status == reqwest::StatusCode::UNAUTHORIZED {
        return Err(PeerHttpError::Unauthorized);
    }
    let text = response.text().await.unwrap_or_default();
    if !status.is_success() {
        let parsed = serde_json::from_str::<Value>(&text).ok();
        let code = parsed
            .as_ref()
            .and_then(|v| v.get("code")?.as_str().map(str::to_string));
        let message = parsed
            .as_ref()
            .and_then(|v| v.get("message")?.as_str().map(str::to_string))
            .unwrap_or_else(|| text.chars().take(300).collect());
        return Err(PeerHttpError::Status(status.as_u16(), code, message));
    }
    // 旧版本对未知 /api 路径回 SPA 的 HTML：当成不支持。
    serde_json::from_str(&text).map_err(|_| {
        PeerHttpError::Status(
            404,
            None,
            "Peer does not speak the bot mesh API".to_string(),
        )
    })
}

pub async fn peer_request(
    endpoint: &PeerEndpoint,
    method: reqwest::Method,
    path: &str,
    body: Option<&Value>,
    timeout: Duration,
) -> Result<Value, PeerHttpError> {
    let mut request = shared_client()
        .request(method, format!("{}{path}", endpoint.base_url))
        .timeout(timeout);
    if let Some(token) = &endpoint.token {
        request = request.bearer_auth(token);
    }
    if let Some(body) = body {
        request = request.json(body);
    }
    let response = request
        .send()
        .await
        .map_err(|error| PeerHttpError::Unreachable(error.to_string()))?;
    read_response(response).await
}

pub async fn peer_get(endpoint: &PeerEndpoint, path: &str) -> Result<Value, PeerHttpError> {
    peer_request(endpoint, reqwest::Method::GET, path, None, CALL_TIMEOUT).await
}

pub async fn peer_post(
    endpoint: &PeerEndpoint,
    path: &str,
    body: &Value,
) -> Result<Value, PeerHttpError> {
    peer_request(
        endpoint,
        reqwest::Method::POST,
        path,
        Some(body),
        CALL_TIMEOUT,
    )
    .await
}

/// 免鉴权存活探针。
pub async fn health_ok(base_url: &str) -> bool {
    let request = shared_client()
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
    let response = shared_client()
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

/// 发现结果与已配对对端的关系。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AttachOutcome {
    /// 这个地址已经是某个对端的候选（用户确认过 / 手填 / 配对时用的）。
    Known(String),
    /// 实例 id 对上了某个已配对对端，但地址是新的：只作为候选，等用户确认。
    Candidate(String),
    None,
}

/// 「最近在线」多久落一次盘（列联系人 / 每条发件跟踪都会解析端点）。
const LAST_SEEN_WRITE_INTERVAL: chrono::Duration = chrono::Duration::seconds(60);

fn last_seen_stale(last_seen_at: Option<&str>, now: chrono::DateTime<chrono::Utc>) -> bool {
    last_seen_at
        .and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok())
        .is_none_or(|at| now - at.with_timezone(&chrono::Utc) >= LAST_SEEN_WRITE_INTERVAL)
}

pub fn peer_kind(device: &DeviceSummary) -> &'static str {
    match device.device.connection {
        DeviceConnection::Direct { .. } => "direct",
        DeviceConnection::Ssh { .. } => "ssh",
    }
}

/// A stalled lookup must not hold hosted work (or a caller) forever.
#[cfg(not(test))]
const RESOLVE_LIMIT: Duration = Duration::from_secs(20);
// 健康对端也受它约束：CI 的 macOS 机器满载时几百毫秒不够起一个线程。
#[cfg(test)]
const RESOLVE_LIMIT: Duration = Duration::from_secs(1);

/// Outcome of one blocking lookup, shared by every caller that joined it.
struct Lookup {
    device: Option<Device>,
    resolved: AppResult<DeviceEndpoint>,
    /// The stored record before this resolution (any device kind).
    record: Option<MeshPeerRecord>,
}

type LookupReceiver = tokio::sync::watch::Receiver<Option<Arc<Lookup>>>;

/// Per-peer single flight: while a lookup thread for a peer is alive, new
/// resolutions join it (even after earlier callers timed out), so a stalled
/// peer holds at most one thread and never affects other peers.
#[derive(Default, Clone)]
struct RunningLookups(Arc<std::sync::Mutex<std::collections::HashMap<String, LookupReceiver>>>);

impl RunningLookups {
    fn lock(&self) -> std::sync::MutexGuard<'_, std::collections::HashMap<String, LookupReceiver>> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }
}

/// Removes the peer's entry when its lookup thread ends (also on panic).
struct LookupDone {
    running: RunningLookups,
    id: String,
}

impl Drop for LookupDone {
    fn drop(&mut self) {
        self.running.lock().remove(&self.id);
    }
}

/// The blocking body of a lookup. Direct addresses are picked from the stored
/// record, so it is read for them. SSH never reads it here (success or
/// failure): a contended follower connection must not keep this shared lookup
/// registered. See [`PeerDirectory::endpoint_with_record`] for the fallback.
fn run_lookup(
    id: &str,
    device: Option<Device>,
    resolve: impl FnOnce() -> anyhow::Result<DeviceEndpoint>,
    read_record: impl FnOnce() -> MeshPeerRecord,
) -> Lookup {
    let Some(device) = device else {
        return Lookup {
            device: None,
            resolved: Err(AppError::coded(
                "MESH_PEER_NOT_FOUND",
                format!("Unknown computer: {id}"),
            )),
            record: None,
        };
    };
    let resolved =
        resolve().map_err(|error| AppError::coded("MESH_PEER_UNREACHABLE", format!("{error:#}")));
    let record = match &device.connection {
        DeviceConnection::Direct { .. } => Some(read_record()),
        DeviceConnection::Ssh { .. } => None,
    };
    Lookup {
        device: Some(device),
        resolved,
        record,
    }
}

fn lookup_failed(message: impl Into<String>) -> Lookup {
    Lookup {
        device: None,
        resolved: Err(AppError::coded("MESH_PEER_UNREACHABLE", message.into())),
        record: None,
    }
}

enum RecordSource {
    Desktop(Arc<MeshPeerRepository>),
    Follower(std::sync::Weak<crate::repository::Database>),
}

impl RecordSource {
    /// Blocking: may wait on the follower connection.
    fn record(&self, devices: &DeviceService, device_id: &str) -> MeshPeerRecord {
        let existing = match self {
            Self::Desktop(repo) => repo.get(device_id).ok().flatten(),
            Self::Follower(db) => db
                .upgrade()
                .and_then(|db| MeshPeerRepository::new(db).get(device_id).ok().flatten()),
        };
        let mut record = existing.unwrap_or_else(|| MeshPeerRecord {
            device_id: device_id.to_string(),
            ..Default::default()
        });
        if let Some(device) = devices.get(device_id) {
            if let DeviceConnection::Direct { base_url } = &device.connection {
                record.merge_address(base_url, MeshAddressSource::Manual);
            }
        }
        record
    }
}

/// 设备注册表 + 组网附加信息。
pub struct PeerDirectory {
    devices: Arc<DeviceService>,
    records: PeerRecords,
    lookups: RunningLookups,
}

enum PeerRecords {
    Desktop(Arc<MeshPeerRepository>),
    // The UI remains the sole writer of discovery metadata. Never retain a
    // follower database across terms just to keep a pending message alive.
    Follower(parking_lot::RwLock<std::sync::Weak<crate::repository::Database>>),
}

impl PeerDirectory {
    pub fn new(devices: Arc<DeviceService>, repo: Arc<MeshPeerRepository>) -> Self {
        Self {
            devices,
            records: PeerRecords::Desktop(repo),
            lookups: Default::default(),
        }
    }

    pub fn follower(devices: Arc<DeviceService>) -> Self {
        Self {
            devices,
            records: PeerRecords::Follower(Default::default()),
            lookups: Default::default(),
        }
    }

    pub fn attach(&self, db: &Arc<crate::repository::Database>) {
        if let PeerRecords::Follower(slot) = &self.records {
            *slot.write() = Arc::downgrade(db);
        }
    }

    /// Forget the term's follower database when that term ends.
    pub fn detach(&self) {
        if let PeerRecords::Follower(slot) = &self.records {
            *slot.write() = std::sync::Weak::new();
        }
    }

    pub fn devices(&self) -> &Arc<DeviceService> {
        &self.devices
    }

    pub fn record(&self, device_id: &str) -> MeshPeerRecord {
        self.record_source().record(&self.devices, device_id)
    }

    /// Owned handles for a record lookup. Taking the follower slot's guard is
    /// brief: a read blocked on the follower connection must not hold up
    /// `detach()` at term end.
    fn record_source(&self) -> RecordSource {
        match &self.records {
            PeerRecords::Desktop(repo) => RecordSource::Desktop(repo.clone()),
            PeerRecords::Follower(slot) => RecordSource::Follower(slot.read().clone()),
        }
    }

    pub fn save(&self, record: &MeshPeerRecord) {
        let PeerRecords::Desktop(repo) = &self.records else {
            return;
        };
        if let Err(error) = repo.upsert(record) {
            tracing::warn!(device = %record.device_id, error = %error, "mesh peer save failed");
        }
    }

    pub fn forget(&self, device_id: &str) {
        if let PeerRecords::Desktop(repo) = &self.records {
            let _ = repo.delete(device_id);
        }
    }

    /// 读 keyring（`has_token`）：必须在阻塞线程上调用。
    pub fn list(&self) -> Vec<MeshPeerView> {
        self.devices
            .list()
            .into_iter()
            .map(|device| MeshPeerView {
                device_id: device.device.id.clone(),
                name: device.device.name.clone(),
                kind: peer_kind(&device),
                target_label: device.target_label.clone(),
                has_token: device.has_token,
                mesh: self.record(&device.device.id),
            })
            .collect()
    }

    /// 给发现到的地址找主人。**不**自动并入：mDNS / Tailscale 的名字与实例 id
    /// 都能伪造，并进去就会被择优选中、带上设备令牌。已知地址回 `Known`；实例 id
    /// 对上但地址是新的回 `Candidate`，由用户在「其他电脑」里确认
    /// （[`Self::confirm_address`]）。主机名不参与匹配。
    pub fn attach_address(&self, instance_id: Option<&str>, url: &str) -> AttachOutcome {
        let Some(url) = crate::models::normalize_mesh_url(url) else {
            return AttachOutcome::None;
        };
        let mut candidate = None;
        // 只读设备清单，不碰 keyring（调用方可能在异步线程上）。
        for device in self.devices.devices() {
            let record = self.record(&device.id);
            if record.source_of(&url).is_some() {
                return AttachOutcome::Known(device.id.clone());
            }
            let by_instance = instance_id
                .filter(|id| !id.is_empty())
                .zip(record.instance_id.as_deref())
                .is_some_and(|(a, b)| a == b);
            if by_instance && candidate.is_none() {
                candidate = Some(device.id.clone());
            }
        }
        candidate.map_or(AttachOutcome::None, AttachOutcome::Candidate)
    }

    /// 用户确认「这个发现到的地址属于该对端」后记为候选。之后连它仍要过持有证明。
    pub fn confirm_address(
        &self,
        device_id: &str,
        url: &str,
        source: MeshAddressSource,
    ) -> AppResult<()> {
        if self.devices.get(device_id).is_none() {
            return Err(AppError::coded(
                "MESH_PEER_NOT_FOUND",
                format!("Unknown computer: {device_id}"),
            ));
        }
        let mut record = self.record(device_id);
        if crate::models::normalize_mesh_url(url).is_none() {
            return Err(AppError::coded(
                "MESH_BAD_REQUEST",
                "Address must be http(s)",
            ));
        }
        if record.merge_address(url, source) {
            self.save(&record);
        }
        Ok(())
    }

    /// 解析可用端点。直连设备按地址候选择优；SSH 设备走 DeviceService 的转发（阻塞）。
    pub async fn endpoint(&self, device_id: &str) -> AppResult<PeerEndpoint> {
        self.endpoint_with_record(device_id).await.0
    }

    /// Same as [`Self::endpoint`], plus the stored record read off the async
    /// worker (for callers that show it when the peer is unreachable).
    pub async fn endpoint_with_record(
        &self,
        device_id: &str,
    ) -> (AppResult<PeerEndpoint>, Option<MeshPeerRecord>) {
        let lookup = self.blocking_lookup(device_id).await;
        let endpoint = self.finish_endpoint(device_id, &lookup).await;
        let record = match lookup.record.clone() {
            None if endpoint.is_err() => self.fallback_record(device_id).await,
            record => record,
        };
        (endpoint, record)
    }

    /// Display-only metadata for an unreachable peer: its own detached read
    /// (never part of the shared lookup), skipped if not available in time.
    async fn fallback_record(&self, device_id: &str) -> Option<MeshPeerRecord> {
        #[cfg(not(test))]
        const LIMIT: Duration = Duration::from_secs(2);
        #[cfg(test)]
        const LIMIT: Duration = Duration::from_millis(100);
        let (devices, source, id) = (
            self.devices.clone(),
            self.record_source(),
            device_id.to_string(),
        );
        let (reply, record) = tokio::sync::oneshot::channel();
        std::thread::Builder::new()
            .name("mesh-peer-record".into())
            .spawn(move || {
                let _ = reply.send(source.record(&devices, &id));
            })
            .ok()?;
        tokio::time::timeout(LIMIT, record).await.ok()?.ok()
    }

    async fn finish_endpoint(&self, device_id: &str, lookup: &Lookup) -> AppResult<PeerEndpoint> {
        let resolved = lookup.resolved.clone()?;
        let device = lookup
            .device
            .clone()
            .ok_or_else(|| lookup_failed("Address lookup ended").resolved.unwrap_err())?;
        let base_url = match device.connection {
            DeviceConnection::Ssh { .. } => resolved.base_url,
            DeviceConnection::Direct { .. } => {
                let mut record = lookup.record.clone().unwrap_or_default();
                match pick_reachable(&record, resolved.token.as_deref()).await {
                    Some(url) => {
                        let now = chrono::Utc::now();
                        let changed = record.preferred_url.as_deref() != Some(url.as_str())
                            || record.last_error.is_some();
                        if changed || last_seen_stale(record.last_seen_at.as_deref(), now) {
                            record.preferred_url = Some(url.clone());
                            record.last_seen_at = Some(now.to_rfc3339());
                            record.last_error = None;
                            if let Some(address) =
                                record.addresses.iter_mut().find(|a| a.url == url)
                            {
                                address.last_ok_at = record.last_seen_at.clone();
                            }
                            self.save(&record);
                        }
                        url
                    }
                    None => {
                        let message = "No trusted address answered (health / possession proof)";
                        if record.last_error.as_deref() != Some(message) {
                            record.last_error = Some(message.into());
                            self.save(&record);
                        }
                        return Err(AppError::coded(
                            "MESH_PEER_UNREACHABLE",
                            format!("{} is offline or unreachable", device.name),
                        ));
                    }
                }
            }
        };
        Ok(PeerEndpoint {
            device_id: device_id.to_string(),
            name: device.name,
            base_url,
            token: resolved.token,
        })
    }

    /// Every blocking step of a resolution (device config, credential store,
    /// SSH forward, follower record read) runs on one detached thread per
    /// peer. Callers wait at most [`RESOLVE_LIMIT`]; runtime teardown never
    /// waits for the thread.
    async fn blocking_lookup(&self, device_id: &str) -> Arc<Lookup> {
        let mut running = self.lookup(device_id);
        let waited = tokio::time::timeout(RESOLVE_LIMIT, async {
            running
                .wait_for(Option::is_some)
                .await
                .ok()
                .and_then(|done| done.clone())
        })
        .await;
        match waited {
            Ok(Some(done)) => done,
            Ok(None) => Arc::new(lookup_failed("Address lookup ended")),
            Err(_) => Arc::new(lookup_failed("Timed out resolving the computer's address")),
        }
    }

    /// Joins the peer's running lookup, or starts one.
    fn lookup(&self, device_id: &str) -> LookupReceiver {
        let mut running = self.lookups.lock();
        if let Some(joined) = running.get(device_id) {
            return joined.clone();
        }
        let (publish, receiver) = tokio::sync::watch::channel(None);
        running.insert(device_id.to_string(), receiver.clone());
        drop(running);
        let done = LookupDone {
            running: self.lookups.clone(),
            id: device_id.to_string(),
        };
        let (devices, source, id) = (
            self.devices.clone(),
            self.record_source(),
            device_id.to_string(),
        );
        let spawned = std::thread::Builder::new()
            .name("mesh-peer-lookup".into())
            .spawn(move || {
                let _done = done;
                let looked_up = run_lookup(
                    &id,
                    devices.get(&id),
                    || devices.endpoint(&id),
                    || source.record(&devices, &id),
                );
                let _ = publish.send(Some(Arc::new(looked_up)));
            });
        match spawned {
            Ok(_) => receiver,
            // The closure (and its `LookupDone`) was dropped: the entry is gone.
            Err(error) => {
                tokio::sync::watch::channel(Some(Arc::new(lookup_failed(error.to_string())))).1
            }
        }
    }

    /// 探测成功后记下对方身份（实例 id / 主机名），供日后归并发现到的地址。
    pub fn remember_identity(&self, device_id: &str, info: &Value) {
        let mut record = self.record(device_id);
        let instance = info
            .get("instanceId")
            .and_then(Value::as_str)
            .map(str::to_string);
        let hostname = info
            .get("hostname")
            .and_then(Value::as_str)
            .map(str::to_string);
        if (instance.is_some() && record.instance_id != instance)
            || (hostname.is_some() && record.hostname != hostname)
        {
            record.instance_id = instance.or(record.instance_id);
            record.hostname = hostname.or(record.hostname);
            self.save(&record);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spawn_thread<T: Send + 'static>(
        work: impl FnOnce() -> T + Send + 'static,
    ) -> std::thread::JoinHandle<T> {
        std::thread::Builder::new().spawn(work).unwrap()
    }

    #[test]
    fn a_held_follower_connection_never_delays_ssh_resolution_or_its_retry() {
        use crate::services::{
            MemoryDeviceTokenStore, SshConnectionService, SshCredentialService, SshMachineService,
        };
        use std::sync::mpsc;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("data.db");
        drop(crate::repository::Database::new(path.clone()).unwrap());
        let follower = Arc::new(
            crate::repository::Database::open_follower(
                &path,
                crate::repository::daemon_follower_window(),
            )
            .unwrap()
            .database,
        );
        let credentials = Arc::new(SshCredentialService::new_memory());
        let devices = Arc::new(DeviceService::new(
            dir.path().join("devices.json"),
            Arc::new(MemoryDeviceTokenStore::default()),
            Arc::new(SshMachineService::new(
                dir.path().join("ssh-machines.json"),
                credentials.clone(),
            )),
            Arc::new(SshConnectionService::new(
                credentials,
                dir.path().join("ssh-known-hosts"),
            )),
        ));
        let (locked_tx, locked) = mpsc::channel();
        let (release, release_rx) = mpsc::channel::<()>();
        let holder = {
            let db = follower.clone();
            spawn_thread(move || {
                db.follower_read(|_| {
                    locked_tx.send(()).unwrap();
                    let _ = release_rx.recv();
                    Ok(())
                })
            })
        };
        locked.recv().unwrap();
        // An SSH device whose forward is already up (the resolver is the
        // fake part); the record read goes to the held follower connection.
        let source = RecordSource::Follower(Arc::downgrade(&follower));
        let device = Device {
            id: "ssh-1".into(),
            name: "Box".into(),
            connection: DeviceConnection::Ssh {
                machine_id: "machine".into(),
                remote_port: 4100,
            },
            created_at: String::new(),
        };
        // First the forward is down, then it recovers; the follower stays held.
        let (done_tx, done) = mpsc::channel();
        {
            let devices = devices.clone();
            spawn_thread(move || {
                for up in [false, true] {
                    let looked_up = run_lookup(
                        "ssh-1",
                        Some(device.clone()),
                        || match up {
                            true => Ok(DeviceEndpoint {
                                base_url: "http://127.0.0.1:4100".into(),
                                token: Some("token".into()),
                            }),
                            false => Err(anyhow::anyhow!("forward is down")),
                        },
                        || source.record(&devices, "ssh-1"),
                    );
                    let _ = done_tx.send(looked_up);
                }
            });
        }
        let failed = done.recv_timeout(Duration::from_secs(2));
        let retried = done.recv_timeout(Duration::from_secs(2));
        release.send(()).unwrap();
        holder.join().unwrap().unwrap();
        let failed = failed.expect("a failed SSH lookup waited on the follower connection");
        assert!(failed.resolved.is_err() && failed.record.is_none());
        let retried = retried.expect("the retry waited on the follower connection");
        assert_eq!(retried.resolved.unwrap().base_url, "http://127.0.0.1:4100");
        assert!(retried.record.is_none());
    }

    #[test]
    fn detach_does_not_wait_for_a_blocked_follower_read() {
        use crate::services::{
            MemoryDeviceTokenStore, SshConnectionService, SshCredentialService, SshMachineService,
        };
        use std::sync::mpsc;
        use std::thread;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("data.db");
        let _desktop = crate::repository::Database::new(path.clone()).unwrap();
        let follower = Arc::new(
            crate::repository::Database::open_follower(
                &path,
                crate::repository::daemon_follower_window(),
            )
            .unwrap()
            .database,
        );
        let credentials = Arc::new(SshCredentialService::new_memory());
        let devices = Arc::new(DeviceService::new(
            dir.path().join("devices.json"),
            Arc::new(MemoryDeviceTokenStore::default()),
            Arc::new(SshMachineService::new(
                dir.path().join("ssh-machines.json"),
                credentials.clone(),
            )),
            Arc::new(SshConnectionService::new(
                credentials,
                dir.path().join("ssh-known-hosts"),
            )),
        ));
        let peers = Arc::new(PeerDirectory::follower(devices));
        peers.attach(&follower);

        // Hold the follower connection so the next peer lookup blocks on it.
        let (locked_tx, locked_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let holder = {
            let db = follower.clone();
            spawn_thread(move || {
                db.follower_read(|_| {
                    locked_tx.send(()).unwrap();
                    let _ = release_rx.recv();
                    Ok(())
                })
            })
        };
        locked_rx.recv().unwrap();
        let reader = {
            let peers = peers.clone();
            spawn_thread(move || peers.record("dev-1"))
        };
        thread::sleep(Duration::from_millis(200));

        let (done_tx, done_rx) = mpsc::channel();
        {
            let peers = peers.clone();
            spawn_thread(move || {
                peers.detach();
                let _ = done_tx.send(());
            });
        }
        let detached = done_rx.recv_timeout(Duration::from_secs(2)).is_ok();
        release_tx.send(()).unwrap();
        holder.join().unwrap().unwrap();
        assert_eq!(reader.join().unwrap().device_id, "dev-1");
        assert!(detached, "detach waited for a blocked follower read");
    }

    #[test]
    fn unsupported_peer_statuses() {
        assert!(PeerHttpError::Status(404, None, String::new()).unsupported());
        assert!(
            PeerHttpError::Status(503, Some("ACP_HOST_UNAVAILABLE".into()), String::new())
                .unsupported()
        );
        assert!(
            !PeerHttpError::Status(403, Some("BOT_REMOTE_DENIED".into()), String::new())
                .unsupported()
        );
        assert!(!PeerHttpError::Unauthorized.unsupported());
    }

    #[derive(Clone, Copy, PartialEq)]
    enum Challenge {
        /// 正确回答（真对端）。
        Honest,
        /// 冒充者：不知道令牌，乱回。
        Forged,
        /// 旧版本：没有 challenge 接口。
        Missing,
    }

    /// 起一台假对端：`/api/health` 恒通、`/api/bots` 要求设备令牌、challenge 按模式回答。
    /// 返回地址与「收到过的 Bearer」记录（冒充者能不能拿到令牌就看它）。
    async fn spawn_peer(challenge: Challenge) -> (String, Arc<std::sync::Mutex<Vec<String>>>) {
        use axum::{
            http::HeaderMap,
            routing::{get, post},
            Json, Router,
        };
        let seen = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let bots_seen = seen.clone();
        let mut app = Router::new()
            .route(
                "/api/health",
                get(|| async { Json(serde_json::json!({"ok": true})) }),
            )
            .route(
                "/api/bots",
                get(move |headers: HeaderMap| {
                    let seen = bots_seen.clone();
                    async move {
                        let auth = headers
                            .get("authorization")
                            .and_then(|v| v.to_str().ok())
                            .unwrap_or_default()
                            .to_string();
                        seen.lock().unwrap().push(auth.clone());
                        if auth == "Bearer ccp_dev_peer" {
                            Ok(Json(serde_json::json!([{"id": "r1", "name": "Remote"}])))
                        } else {
                            Err(axum::http::StatusCode::UNAUTHORIZED)
                        }
                    }
                }),
            );
        if challenge != Challenge::Missing {
            app = app.route(
                "/api/device/challenge",
                post(move |Json(body): Json<Value>| async move {
                    let nonce = body["nonce"].as_str().unwrap_or_default().to_string();
                    let proof = if challenge == Challenge::Honest {
                        crate::services::mesh_proof::expected_proof("ccp_dev_peer", &nonce).1
                    } else {
                        "00".repeat(32)
                    };
                    Json(serde_json::json!({"proof": proof}))
                }),
            );
        }
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (url, seen)
    }

    fn directory_with_device(dir: &tempfile::TempDir, manual_url: &str) -> (PeerDirectory, String) {
        use crate::models::{DeviceAddRequest, DeviceConnection};
        use crate::services::{
            MemoryDeviceTokenStore, SshConnectionService, SshCredentialService, SshMachineService,
        };
        let credentials = Arc::new(SshCredentialService::new_memory());
        let devices = Arc::new(DeviceService::new(
            dir.path().join("devices.json"),
            Arc::new(MemoryDeviceTokenStore::default()),
            Arc::new(SshMachineService::new(
                dir.path().join("ssh-machines.json"),
                credentials.clone(),
            )),
            Arc::new(SshConnectionService::new(
                credentials,
                dir.path().join("known-hosts"),
            )),
        ));
        let device = devices
            .add(DeviceAddRequest {
                name: "Studio".into(),
                connection: DeviceConnection::Direct {
                    base_url: manual_url.into(),
                },
                token: Some("ccp_dev_peer".into()),
            })
            .unwrap();
        let db = Arc::new(crate::repository::Database::new(dir.path().join("data.db")).unwrap());
        let directory = PeerDirectory::new(devices, Arc::new(MeshPeerRepository::new(db)));
        let mut record = directory.record(&device.id);
        record.instance_id = Some("inst-b".into());
        directory.save(&record);
        (directory, device.id)
    }

    /// 真对端只有 Tailscale 地址能通：发现结果只是候选，用户确认后要过持有证明，
    /// 通过才带令牌拿 `/api/bots`。
    #[tokio::test]
    async fn confirmed_discovered_address_is_used_after_possession_proof() {
        let (live, _) = spawn_peer(Challenge::Honest).await;
        let dir = tempfile::tempdir().unwrap();
        // 手填地址是个关着的端口；真正能通的地址来自「发现」。
        let (directory, device_id) = directory_with_device(&dir, "http://127.0.0.1:9");
        assert_eq!(
            directory.attach_address(Some("inst-b"), &live),
            AttachOutcome::Candidate(device_id.clone()),
            "instance id match is only a candidate"
        );
        assert!(
            directory.endpoint(&device_id).await.is_err(),
            "unconfirmed candidates are never dialled"
        );
        directory
            .confirm_address(&device_id, &live, MeshAddressSource::Tailscale)
            .unwrap();
        assert_eq!(
            directory.attach_address(Some("other"), &live),
            AttachOutcome::Known(device_id.clone())
        );

        let endpoint = directory.endpoint(&device_id).await.unwrap();
        assert_eq!(endpoint.base_url, live);
        let saved = directory.record(&device_id);
        assert_eq!(saved.preferred_url.as_deref(), Some(live.as_str()));
        assert!(saved.last_seen_at.is_some());
        let bots = peer_get(&endpoint, "/api/bots").await.unwrap();
        assert_eq!(super::super::parse_bot_list(&bots)[0].name, "Remote");
        let anonymous = PeerEndpoint {
            token: None,
            ..endpoint
        };
        assert!(matches!(
            peer_get(&anonymous, "/api/bots").await,
            Err(PeerHttpError::Unauthorized)
        ));
    }

    /// 冒充者（伪造 mDNS 同实例 id）即使被用户确认，也答不出证明，拿不到令牌；
    /// 旧版本对端（无 challenge）的自动发现地址同样不发令牌。
    #[tokio::test]
    async fn forged_or_legacy_discovered_peers_never_receive_the_token() {
        for mode in [Challenge::Forged, Challenge::Missing] {
            let (fake, seen) = spawn_peer(mode).await;
            let dir = tempfile::tempdir().unwrap();
            let (directory, device_id) = directory_with_device(&dir, "http://127.0.0.1:9");
            directory
                .confirm_address(&device_id, &fake, MeshAddressSource::Lan)
                .unwrap();
            let error = directory.endpoint(&device_id).await.unwrap_err();
            assert_eq!(error.code(), Some("MESH_PEER_UNREACHABLE"));
            assert!(seen.lock().unwrap().is_empty(), "token must not leak");
        }
    }

    /// 旧版本对端：手填地址照常带令牌（用户亲手填的，不需要证明）。
    #[tokio::test]
    async fn manual_address_works_with_legacy_peers() {
        let (live, seen) = spawn_peer(Challenge::Missing).await;
        let dir = tempfile::tempdir().unwrap();
        let (directory, device_id) = directory_with_device(&dir, &live);
        let endpoint = directory.endpoint(&device_id).await.unwrap();
        assert_eq!(endpoint.base_url, live);
        peer_get(&endpoint, "/api/bots").await.unwrap();
        assert_eq!(seen.lock().unwrap().as_slice(), ["Bearer ccp_dev_peer"]);
    }

    #[test]
    fn proof_classification() {
        let eq = |a: &str, b: &str| a == b;
        let ok = serde_json::json!({"proof": "abc"});
        assert_eq!(
            classify_proof(200, Some(&ok), "abc", eq),
            ProofOutcome::Verified
        );
        assert_eq!(
            classify_proof(200, Some(&ok), "xyz", eq),
            ProofOutcome::Failed
        );
        let unknown = serde_json::json!({"code": "MESH_CHALLENGE_UNKNOWN"});
        assert_eq!(
            classify_proof(404, Some(&unknown), "abc", eq),
            ProofOutcome::Failed
        );
        assert_eq!(
            classify_proof(404, None, "abc", eq),
            ProofOutcome::Unsupported
        );
        assert_eq!(
            classify_proof(405, None, "abc", eq),
            ProofOutcome::Unsupported
        );
        assert_eq!(
            classify_proof(200, None, "abc", eq),
            ProofOutcome::Unsupported
        );
        assert_eq!(classify_proof(500, None, "abc", eq), ProofOutcome::Failed);
    }

    #[test]
    fn last_seen_writes_are_throttled() {
        let now = chrono::Utc::now();
        assert!(last_seen_stale(None, now));
        assert!(last_seen_stale(Some("garbage"), now));
        let recent = (now - chrono::Duration::seconds(5)).to_rfc3339();
        assert!(!last_seen_stale(Some(&recent), now));
        let old = (now - chrono::Duration::seconds(120)).to_rfc3339();
        assert!(last_seen_stale(Some(&old), now));
    }

    #[test]
    fn peer_errors_keep_remote_codes() {
        let error = PeerHttpError::Status(409, Some("MESH_LOOP_DETECTED".into()), "x".into())
            .into_app_error();
        assert_eq!(error.code(), Some("MESH_LOOP_DETECTED"));
        assert_eq!(
            PeerHttpError::Unauthorized.into_app_error().code(),
            Some("MESH_PEER_UNAUTHORIZED")
        );
    }
}
