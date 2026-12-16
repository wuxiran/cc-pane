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
#[path = "directory_tests.rs"]
mod tests;
