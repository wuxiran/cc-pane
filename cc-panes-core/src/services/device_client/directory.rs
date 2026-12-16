//! 设备目录：设备注册表 + 地址候选（`mesh_peers` 表）→ 可用端点。
//!
//! 设备本体在 [`DeviceService`]（docs/111，令牌在 keyring），附加信息（地址候选 /
//! 实例 id / 最近在线）在 `mesh_peers` 表。探测只在被调用时做，不起任何按设备的常驻轮询。

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::Value;

use super::address::pick_reachable;
use crate::models::{
    Device, DeviceConnection, DeviceEndpoint, DeviceSummary, MeshAddressSource, MeshPeerRecord,
};
use crate::repository::MeshPeerRepository;
use crate::services::DeviceService;
use crate::utils::{AppError, AppResult};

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
/// registered. See [`DeviceDirectory::endpoint_with_record`] for the fallback.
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
pub struct DeviceDirectory {
    devices: Arc<DeviceService>,
    records: PeerRecords,
    lookups: RunningLookups,
    terminal_picks: std::sync::Mutex<HashMap<String, Arc<std::sync::Mutex<Option<TerminalPick>>>>>,
}

/// 自动发现的地址多久重做一次持有证明。
const DISCOVERED_PICK_TTL: Duration = Duration::from_secs(30);
/// 设备离线时，多久才再探测一轮。
const OFFLINE_PICK_TTL: Duration = Duration::from_secs(5);
/// 一轮探测的总上限（两批、每个地址各自还有更短的超时）。
const PROBE_LIMIT: Duration = Duration::from_secs(8);

struct TerminalPick {
    /// 解析时的手填地址与令牌：任一变化即作废。
    manual_url: String,
    token: Option<String>,
    url: String,
    /// `false` = 没有地址能通，`url` 只是退回的手填地址。
    reached: bool,
    expires_at: Option<Instant>,
}

/// 从同步代码跑异步探测。用进程级常驻 runtime：调用方可能已在 tokio 线程上（不能
/// `block_on`），而临时 runtime 退出会弄断共享连接池里由它驱动的连接。
fn run_probe<T: Send + 'static>(
    probe: impl std::future::Future<Output = Option<T>> + Send + 'static,
) -> Option<T> {
    static RUNTIME: std::sync::OnceLock<Option<tokio::runtime::Runtime>> =
        std::sync::OnceLock::new();
    let runtime = RUNTIME
        .get_or_init(|| {
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
                .thread_name("device-probe")
                .enable_all()
                .build()
                .ok()
        })
        .as_ref()?;
    let (reply, result) = std::sync::mpsc::channel();
    runtime.spawn(async move {
        let _ = reply.send(probe.await);
    });
    result.recv_timeout(PROBE_LIMIT).ok().flatten()
}

enum PeerRecords {
    Desktop(Arc<MeshPeerRepository>),
    // The UI remains the sole writer of discovery metadata. Never retain a
    // follower database across terms just to keep a pending message alive.
    Follower(parking_lot::RwLock<std::sync::Weak<crate::repository::Database>>),
}

impl DeviceDirectory {
    pub fn new(devices: Arc<DeviceService>, repo: Arc<MeshPeerRepository>) -> Self {
        Self {
            devices,
            records: PeerRecords::Desktop(repo),
            lookups: Default::default(),
            terminal_picks: Default::default(),
        }
    }

    pub fn follower(devices: Arc<DeviceService>) -> Self {
        Self {
            devices,
            records: PeerRecords::Follower(Default::default()),
            lookups: Default::default(),
            terminal_picks: Default::default(),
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
    pub async fn endpoint(&self, device_id: &str) -> AppResult<DeviceEndpoint> {
        self.endpoint_with_record(device_id).await.0
    }

    /// Same as [`Self::endpoint`], plus the stored record read off the async
    /// worker (for callers that show it when the peer is unreachable).
    pub async fn endpoint_with_record(
        &self,
        device_id: &str,
    ) -> (AppResult<DeviceEndpoint>, Option<MeshPeerRecord>) {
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

    async fn finish_endpoint(&self, device_id: &str, lookup: &Lookup) -> AppResult<DeviceEndpoint> {
        let resolved = lookup.resolved.clone()?;
        let device = lookup
            .device
            .clone()
            .ok_or_else(|| lookup_failed("Address lookup ended").resolved.unwrap_err())?;
        let base_url = match device.connection {
            DeviceConnection::Ssh { .. } => resolved.base_url,
            DeviceConnection::Direct { .. } => {
                let record = lookup.record.clone().unwrap_or_default();
                let picked = pick_reachable(&record, resolved.token.as_deref()).await;
                self.note_pick(device_id, picked.as_deref());
                picked.ok_or_else(|| {
                    AppError::coded(
                        "MESH_PEER_UNREACHABLE",
                        format!("{} is offline or unreachable", device.name),
                    )
                })?
            }
        };
        Ok(DeviceEndpoint {
            device_id: device_id.to_string(),
            name: device.name,
            base_url,
            token: resolved.token,
        })
    }

    /// 记下一次直连择优的结果（首选地址 / 最近在线 / 错误），只在有变化或过期时落盘。
    ///
    /// 重新读一遍再改：探测要几秒，期间用户可能刚确认了新地址或删了设备，
    /// 整行写回探测前的旧记录会把它们盖掉。
    fn note_pick(&self, device_id: &str, picked: Option<&str>) {
        if !matches!(self.records, PeerRecords::Desktop(_)) || self.devices.get(device_id).is_none()
        {
            return;
        }
        let mut record = self.record(device_id);
        let Some(url) = picked else {
            let message = "No trusted address answered (health / possession proof)";
            if record.last_error.as_deref() != Some(message) {
                record.last_error = Some(message.into());
                self.save(&record);
            }
            return;
        };
        let now = chrono::Utc::now();
        let changed = record.preferred_url.as_deref() != Some(url) || record.last_error.is_some();
        if changed || last_seen_stale(record.last_seen_at.as_deref(), now) {
            record.preferred_url = Some(url.to_string());
            record.last_seen_at = Some(now.to_rfc3339());
            record.last_error = None;
            if let Some(address) = record.addresses.iter_mut().find(|a| a.url == url) {
                address.last_ok_at = record.last_seen_at.clone();
            }
            self.save(&record);
        }
    }

    /// 面板与审批用：择优失败时退回用户手填的地址，由请求自己的（更长的）超时决定
    /// 通不通。存活探测只给 1.5 秒，慢链路不能因此被直接判成离线。
    pub async fn endpoint_or_manual(&self, device_id: &str) -> AppResult<DeviceEndpoint> {
        let error = match self.endpoint(device_id).await {
            Ok(endpoint) => return Ok(endpoint),
            Err(error) => error,
        };
        let is_direct = self
            .devices
            .get(device_id)
            .is_some_and(|device| matches!(device.connection, DeviceConnection::Direct { .. }));
        if !is_direct {
            return Err(error);
        }
        // 直连设备这里只读本地配置和令牌，不连网；keyring 可能慢，放阻塞线程。
        let (devices, id) = (self.devices.clone(), device_id.to_string());
        tokio::task::spawn_blocking(move || devices.endpoint(&id))
            .await
            .map_err(|error| AppError::from(error.to_string()))?
            .map_err(|error| AppError::from(format!("{error:#}")))
    }

    /// 终端用的同步解析（可能阻塞，任何线程都能调）。终端每次按键都要端点，所以直连
    /// 设备的择优结果会缓存，直到 [`Self::invalidate`]、令牌 / 配置变化或到期。
    ///
    /// - 只考虑 `http://` 候选（终端客户端是裸 TCP，不支持 TLS）；
    /// - 自动发现的地址到期后必须重过持有证明：IP 可能已被别的机器占用；
    /// - 全都不通时退回用户手填的地址，让调用方得到真实的连接错误，并短暂缓存，
    ///   免得离线期间每次按键都探测一轮。
    pub fn terminal_endpoint(&self, device_id: &str) -> AppResult<DeviceEndpoint> {
        let mut endpoint = self
            .devices
            .endpoint(device_id)
            .map_err(|error| AppError::from(format!("{error:#}")))?;
        let is_direct = self
            .devices
            .get(device_id)
            .is_some_and(|device| matches!(device.connection, DeviceConnection::Direct { .. }));
        if !is_direct {
            return Ok(endpoint);
        }
        // 每台设备一把锁：并发调用合并成一次探测，慢设备不挡别的设备。
        let slot = self
            .terminal_picks
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .entry(device_id.to_string())
            .or_default()
            .clone();
        let mut slot = slot.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(pick) = slot.as_ref() {
            if pick.manual_url == endpoint.base_url
                && pick.token == endpoint.token
                && pick.expires_at.is_none_or(|at| Instant::now() < at)
            {
                endpoint.base_url = pick.url.clone();
                return Ok(endpoint);
            }
        }
        let record = self.record(device_id);
        let mut candidates = record.clone();
        candidates
            .addresses
            .retain(|address| address.url.starts_with("http://"));
        candidates.preferred_url = candidates
            .preferred_url
            .filter(|url| url.starts_with("http://"));
        let token = endpoint.token.clone();
        let picked = run_probe(async move { pick_reachable(&candidates, token.as_deref()).await });
        let reached = picked.is_some();
        let (url, ttl) = match picked {
            Some(url) => {
                let discovered = record
                    .source_of(&url)
                    .is_none_or(|source| source.requires_proof());
                (url, discovered.then_some(DISCOVERED_PICK_TTL))
            }
            None => (endpoint.base_url.clone(), Some(OFFLINE_PICK_TTL)),
        };
        // 只在换到新地址时写库；「最近在线」由组网与设备面板维护。
        if reached && slot.as_ref().is_none_or(|pick| pick.url != url) {
            self.note_pick(device_id, Some(&url));
        }
        *slot = Some(TerminalPick {
            manual_url: endpoint.base_url.clone(),
            token: endpoint.token.clone(),
            url: url.clone(),
            reached,
            expires_at: ttl.map(|ttl| Instant::now() + ttl),
        });
        endpoint.base_url = url;
        Ok(endpoint)
    }

    /// 网络错误后调用：丢掉 SSH 转发与终端的择优缓存，下次重新解析。
    ///
    /// 「全都不通」的结果保留到它自己到期：离线时每次请求都会失败并走到这里，
    /// 清掉它就等于每次按键都重新探测一轮。正在探测的设备也不动，它马上有新结果。
    pub fn invalidate(&self, device_id: &str) {
        self.devices.drop_forward(device_id);
        let slot = self
            .terminal_picks
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(device_id)
            .cloned();
        if let Some(slot) = slot {
            if let Ok(mut pick) = slot.try_lock() {
                if pick.as_ref().is_some_and(|pick| pick.reached) {
                    *pick = None;
                }
            };
        }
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
                // 也覆盖 panic：展开时 `done` 一样会移除登记。
                let done = done;
                let looked_up = run_lookup(
                    &id,
                    devices.get(&id),
                    || devices.endpoint(&id),
                    || source.record(&devices, &id),
                );
                // 先移除登记再发布：否则拿到结果后立刻 `invalidate` 重解析的调用方，
                // 可能又并入这次已结束的查询，拿回旧的转发端口。
                drop(done);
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
    use super::super::address::{classify_proof, ProofOutcome};
    use super::super::http::{get as peer_get, DeviceHttpError};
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
                                device_id: "ssh-1".into(),
                                name: "Box".into(),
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
        let peers = Arc::new(DeviceDirectory::follower(devices));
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
        assert!(DeviceHttpError::Status(404, None, String::new()).unsupported());
        assert!(
            DeviceHttpError::Status(503, Some("ACP_HOST_UNAVAILABLE".into()), String::new())
                .unsupported()
        );
        assert!(
            !DeviceHttpError::Status(403, Some("BOT_REMOTE_DENIED".into()), String::new())
                .unsupported()
        );
        assert!(!DeviceHttpError::Unauthorized.unsupported());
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

    fn directory_with_device(
        dir: &tempfile::TempDir,
        manual_url: &str,
    ) -> (DeviceDirectory, String) {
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
        let directory = DeviceDirectory::new(devices, Arc::new(MeshPeerRepository::new(db)));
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
        assert_eq!(
            crate::services::bot_mesh::parse_bot_list(&bots)[0].name,
            "Remote"
        );
        let anonymous = DeviceEndpoint {
            token: None,
            ..endpoint
        };
        assert!(matches!(
            peer_get(&anonymous, "/api/bots").await,
            Err(DeviceHttpError::Unauthorized)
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

    /// 会数探测次数的假对端：`/api/health` 按开关应答，challenge 恒诚实。
    async fn spawn_counting_peer(healthy: bool) -> (String, Arc<std::sync::atomic::AtomicUsize>) {
        use axum::{routing::get, routing::post, Json, Router};
        use std::sync::atomic::{AtomicUsize, Ordering};
        let probes = Arc::new(AtomicUsize::new(0));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let (health, challenge) = (probes.clone(), probes.clone());
        let app = Router::new()
            .route(
                "/api/health",
                get(move || async move {
                    health.fetch_add(1, Ordering::SeqCst);
                    Json(serde_json::json!({"ok": healthy}))
                }),
            )
            .route(
                "/api/device/challenge",
                post(move |Json(body): Json<Value>| async move {
                    challenge.fetch_add(1, Ordering::SeqCst);
                    let nonce = body["nonce"].as_str().unwrap_or_default().to_string();
                    let proof =
                        crate::services::mesh_proof::expected_proof("ccp_dev_peer", &nonce).1;
                    Json(serde_json::json!({"proof": proof}))
                }),
            );
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (url, probes)
    }

    fn expire_terminal_pick(directory: &DeviceDirectory, device_id: &str) {
        let slot = directory.terminal_picks.lock().unwrap()[device_id].clone();
        slot.lock().unwrap().as_mut().unwrap().expires_at = Some(Instant::now());
    }

    /// 换了 IP 的设备：手填地址不通，终端切到已确认的发现地址；缓存到期必须重过证明。
    /// 在 tokio 工作线程里调用（事件桥就是这样用的），不能 panic。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn terminal_switches_to_a_confirmed_address_and_reproves_it_after_expiry() {
        use std::sync::atomic::Ordering;
        let (live, probes) = spawn_counting_peer(true).await;
        let dir = tempfile::tempdir().unwrap();
        let (directory, device_id) = directory_with_device(&dir, "http://127.0.0.1:9");
        directory
            .confirm_address(&device_id, &live, MeshAddressSource::Tailscale)
            .unwrap();
        tokio::spawn(async move {
            let endpoint = directory.terminal_endpoint(&device_id).unwrap();
            assert_eq!(endpoint.base_url, live);
            assert_eq!(endpoint.token.as_deref(), Some("ccp_dev_peer"));
            assert_eq!(
                directory.record(&device_id).preferred_url.as_deref(),
                Some(live.as_str())
            );
            let first = probes.load(Ordering::SeqCst);
            directory.terminal_endpoint(&device_id).unwrap();
            assert_eq!(probes.load(Ordering::SeqCst), first, "cached");
            expire_terminal_pick(&directory, &device_id);
            directory.terminal_endpoint(&device_id).unwrap();
            assert_eq!(probes.load(Ordering::SeqCst), first + 1, "proven again");
        })
        .await
        .unwrap();
    }

    /// 已在用的发现地址被别的机器占用：到期重验不过，就不再指向它。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn terminal_drops_a_discovered_address_that_fails_to_prove_itself_again() {
        let (live, _) = spawn_peer(Challenge::Honest).await;
        let dir = tempfile::tempdir().unwrap();
        let (directory, device_id) = directory_with_device(&dir, "http://127.0.0.1:9");
        directory
            .confirm_address(&device_id, &live, MeshAddressSource::Tailscale)
            .unwrap();
        assert_eq!(
            directory.terminal_endpoint(&device_id).unwrap().base_url,
            live
        );
        // 同一个缓存项换成冒充者的地址，等价于这个 IP 换了主人。
        let (fake, _) = spawn_peer(Challenge::Forged).await;
        let mut record = directory.record(&device_id);
        record.addresses.retain(|address| address.url != live);
        record.preferred_url = Some(fake.clone());
        record.merge_address(&fake, MeshAddressSource::Tailscale);
        directory.save(&record);
        let slot = directory.terminal_picks.lock().unwrap()[&device_id].clone();
        slot.lock().unwrap().as_mut().unwrap().url = fake.clone();
        expire_terminal_pick(&directory, &device_id);
        assert_eq!(
            directory.terminal_endpoint(&device_id).unwrap().base_url,
            "http://127.0.0.1:9"
        );
    }

    /// 健康检查没通过时，面板 / 审批仍用手填地址发真实请求；不会退到未证明的发现地址。
    #[tokio::test]
    async fn panel_falls_back_to_the_manual_address_only() {
        let (slow, _) = spawn_counting_peer(false).await;
        let (fake, _) = spawn_peer(Challenge::Forged).await;
        let dir = tempfile::tempdir().unwrap();
        let (directory, device_id) = directory_with_device(&dir, &slow);
        directory
            .confirm_address(&device_id, &fake, MeshAddressSource::Lan)
            .unwrap();
        assert!(directory.endpoint(&device_id).await.is_err());
        let endpoint = directory.endpoint_or_manual(&device_id).await.unwrap();
        assert_eq!(endpoint.base_url, slow);
        assert_eq!(endpoint.token.as_deref(), Some("ccp_dev_peer"));
        assert!(directory.endpoint_or_manual("missing").await.is_err());
    }

    /// 探测期间确认的新地址不能被探测结果盖掉；已删除的设备不能被写回来。
    #[tokio::test]
    async fn noting_a_pick_keeps_concurrent_edits() {
        let dir = tempfile::tempdir().unwrap();
        let (directory, device_id) = directory_with_device(&dir, "http://127.0.0.1:9");
        let added = "http://100.64.0.9:18765";
        directory
            .confirm_address(&device_id, added, MeshAddressSource::Tailscale)
            .unwrap();
        directory.note_pick(&device_id, Some("http://127.0.0.1:9"));
        let record = directory.record(&device_id);
        assert_eq!(record.preferred_url.as_deref(), Some("http://127.0.0.1:9"));
        assert!(record.source_of(added).is_some());

        directory.devices().remove(&device_id).unwrap();
        directory.forget(&device_id);
        directory.note_pick(&device_id, Some("http://127.0.0.1:9"));
        assert!(directory.record(&device_id).preferred_url.is_none());
    }

    /// 冒充者 / 旧版本的发现地址通不过证明：终端退回手填地址，绝不指向它们。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn terminal_never_targets_unproven_discovered_addresses() {
        for mode in [Challenge::Forged, Challenge::Missing] {
            let (fake, _) = spawn_peer(mode).await;
            let dir = tempfile::tempdir().unwrap();
            let (directory, device_id) = directory_with_device(&dir, "http://127.0.0.1:9");
            directory
                .confirm_address(&device_id, &fake, MeshAddressSource::Lan)
                .unwrap();
            let endpoint = directory.terminal_endpoint(&device_id).unwrap();
            assert_eq!(endpoint.base_url, "http://127.0.0.1:9");
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn terminal_pick_is_cached_until_invalidated_or_the_token_changes() {
        use std::sync::atomic::Ordering;
        let (live, probes) = spawn_counting_peer(true).await;
        let dir = tempfile::tempdir().unwrap();
        let (directory, device_id) = directory_with_device(&dir, &live);
        for _ in 0..5 {
            let endpoint = directory.terminal_endpoint(&device_id).unwrap();
            assert_eq!(endpoint.base_url, live);
        }
        assert_eq!(probes.load(Ordering::SeqCst), 1);
        directory.invalidate(&device_id);
        directory.terminal_endpoint(&device_id).unwrap();
        assert_eq!(probes.load(Ordering::SeqCst), 2);
        directory
            .devices()
            .set_token(&device_id, "ccp_dev_new")
            .unwrap();
        let endpoint = directory.terminal_endpoint(&device_id).unwrap();
        assert_eq!(endpoint.token.as_deref(), Some("ccp_dev_new"));
        assert_eq!(probes.load(Ordering::SeqCst), 3);
    }

    /// 离线：退回手填地址；失败后的 `invalidate` 也不会触发每次按键一轮的探测。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn offline_terminal_falls_back_to_the_manual_address_without_probing_every_call() {
        use std::sync::atomic::Ordering;
        let (down, probes) = spawn_counting_peer(false).await;
        let dir = tempfile::tempdir().unwrap();
        let (directory, device_id) = directory_with_device(&dir, &down);
        for _ in 0..5 {
            let endpoint = directory.terminal_endpoint(&device_id).unwrap();
            assert_eq!(endpoint.base_url, down);
            directory.invalidate(&device_id);
        }
        assert_eq!(probes.load(Ordering::SeqCst), 1);
        expire_terminal_pick(&directory, &device_id);
        directory.terminal_endpoint(&device_id).unwrap();
        assert_eq!(probes.load(Ordering::SeqCst), 2);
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
        let error = DeviceHttpError::Status(409, Some("MESH_LOOP_DETECTED".into()), "x".into())
            .into_app_error();
        assert_eq!(error.code(), Some("MESH_LOOP_DETECTED"));
        assert_eq!(
            DeviceHttpError::Unauthorized.into_app_error().code(),
            Some("MESH_PEER_UNAUTHORIZED")
        );
    }
}
