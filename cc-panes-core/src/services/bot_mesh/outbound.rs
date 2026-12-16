//! 本机发出的消息：发给本机或其他电脑上的 Bot，跟踪回复与待审批（outbox）。
//!
//! 每条在途发件一个跟踪任务（总数有上限），终态即停——不按对端常驻轮询。

use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tracing::warn;

use super::deliver::{is_remote_origin, InboundRequest};
use super::records::{MeshError, MeshFrom, MeshMessage, MeshMessageStatus, MeshRelay, OutboxEntry};
use super::{trace, BotMeshService, LOCAL_DEVICE, OUTBOX_CHANGED_EVENT};
use crate::models::DeviceEndpoint;
use crate::services::bot_service::bot_chat_id;
use crate::services::device_client::http;
use crate::utils::{AppError, AppResult};

const MAX_TRACKED: usize = 16;
/// 回复跟踪的轮询间隔：有变化就回到最短，连续没变化逐次翻倍到上限。
#[cfg(not(test))]
const POLL_MIN: Duration = Duration::from_millis(1200);
#[cfg(test)]
const POLL_MIN: Duration = Duration::from_millis(50);
const POLL_MAX: Duration = Duration::from_secs(10);
/// Absolute: covers sleeps, retries and endpoint resolution.
#[cfg(not(test))]
const TRACK_LIMIT: Duration = Duration::from_secs(65 * 60);
#[cfg(test)]
const TRACK_LIMIT: Duration = Duration::from_millis(600);
const MAX_POLL_FAILURES: u32 = 10;

/// 谁在发：界面（人）或某个 Bot / agent 经 MCP。
#[derive(Debug, Clone)]
pub struct Sender {
    /// 本机桌面界面 = `desktop`；MCP = `bot:<id>` 或 `mcp`。
    pub label: String,
    /// 经 MCP 调用的 Bot（接力它正在服务的 trace）。
    pub caller_bot: Option<String>,
    /// agent 发起（MCP）至少算 1 跳。
    pub agent: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SendRequest {
    /// `local` / 缺省 = 本机；否则设备 id。
    #[serde(default)]
    pub device_id: Option<String>,
    pub bot_id: String,
    pub text: String,
    #[serde(default)]
    pub prompt_id: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WaitResult {
    pub timed_out: bool,
    pub entry: OutboxEntry,
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn is_local(device_id: Option<&str>) -> bool {
    device_id.is_none_or(|id| id.is_empty() || id == LOCAL_DEVICE)
}

impl BotMeshService {
    /// 本条消息的 trace / hops / 链路来源：调用方 Bot 正在服务某条组网消息就接力
    /// （原始来源与策略一并沿用，下游取更严一档），否则开新 trace。
    pub fn next_hop(&self, sender: &Sender) -> AppResult<Hop> {
        let inherited = sender
            .caller_bot
            .as_deref()
            .and_then(|bot| self.active_trace(bot));
        let hop = plan_hop(inherited, sender);
        trace::check_hops(hop.hops)?;
        if let Some(bot) = &sender.caller_bot {
            self.guard.mark(&hop.trace_id, bot);
        }
        Ok(hop)
    }

    pub async fn send(
        self: &Arc<Self>,
        request: SendRequest,
        sender: Sender,
    ) -> AppResult<OutboxEntry> {
        if self.outbox.count_where(|e| !e.status.is_terminal()) >= MAX_TRACKED {
            return Err(AppError::coded(
                "MESH_BUSY",
                "Too many messages waiting for replies; retry later",
            ));
        }
        // Before any delivery: the ack and the reply tracking below count as
        // hosted work until tracking ends (terminal, removed or timed out).
        let work = self.admit_work()?;
        let Hop {
            trace_id,
            hops,
            relay,
        } = self.next_hop(&sender)?;
        let device_id = request.device_id.clone().filter(|id| !is_local(Some(id)));
        let prompt_id = request
            .prompt_id
            .clone()
            .filter(|id| !id.trim().is_empty())
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
        let from = MeshFrom {
            device: Some(self.device_name()),
            instance_id: self.instance_id(),
            bot: sender.caller_bot.clone(),
            bot_name: sender
                .caller_bot
                .as_deref()
                .and_then(|id| self.bots.get(id).ok())
                .map(|bot| bot.name),
            user: (!sender.agent).then(|| "owner".to_string()),
        };
        let inbound = InboundRequest {
            text: request.text.clone(),
            prompt_id: Some(prompt_id.clone()),
            trace_id: Some(trace_id.clone()),
            hops: Some(hops),
            from,
            relay,
        };
        let (device_name, bot_name, accepted_prompt) = match &device_id {
            None => {
                let bot_name = self
                    .bots
                    .get(&request.bot_id)
                    .map(|b| b.name)
                    .unwrap_or_default();
                let ack = self
                    .deliver(&request.bot_id, inbound, sender.label.clone())
                    .await?;
                (self.device_name(), bot_name, ack.prompt_id)
            }
            Some(device_id) => {
                let endpoint = self.resolve(device_id).await?;
                let body = serde_json::to_value(RemoteBody::from(&inbound)).unwrap_or(Value::Null);
                let ack = http::post(
                    &endpoint,
                    &format!(
                        "/api/bots/{}/messages",
                        urlencoding::encode(&request.bot_id)
                    ),
                    &body,
                )
                .await
                .map_err(|e| e.into_app_error())?;
                let bot_name = self.remote_bot_name(device_id, &request.bot_id);
                let prompt = ack
                    .get("promptId")
                    .and_then(Value::as_str)
                    .unwrap_or(&prompt_id)
                    .to_string();
                (endpoint.name, bot_name, prompt)
            }
        };
        let entry = OutboxEntry {
            id: accepted_prompt,
            device_id: device_id
                .clone()
                .unwrap_or_else(|| LOCAL_DEVICE.to_string()),
            device_name,
            bot_id: request.bot_id.clone(),
            bot_name,
            text: request.text.trim().to_string(),
            trace_id,
            hops,
            sender: sender.label,
            status: MeshMessageStatus::Queued,
            reply: None,
            error: None,
            pending_permissions: Vec::new(),
            created_at: now_ms(),
            updated_at: now_ms(),
        };
        self.outbox.insert(entry.id.clone(), entry.clone());
        self.emit(OUTBOX_CHANGED_EVENT, entry.clone());
        let this = self.clone();
        let id = entry.id.clone();
        self.app
            .runtime
            .spawn(async move { this.track(id, work).await });
        Ok(entry)
    }

    fn remote_bot_name(&self, device_id: &str, bot_id: &str) -> String {
        self.contacts_cache
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(device_id)
            .and_then(|(_, group)| {
                group
                    .bots
                    .iter()
                    .find(|b| b.id == bot_id)
                    .map(|b| b.name.clone())
            })
            .unwrap_or_else(|| bot_id.to_string())
    }

    pub fn outbox(&self) -> Vec<OutboxEntry> {
        self.outbox.list()
    }

    pub fn outbox_entry(&self, id: &str) -> Option<OutboxEntry> {
        self.outbox.get(id)
    }

    pub fn clear_outbox_entry(&self, id: &str) {
        self.outbox.remove(id);
    }

    /// 等一条发件到终态（MCP `message_contact` 用）。
    pub async fn wait(&self, id: &str, timeout: Duration) -> AppResult<WaitResult> {
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            let entry = self
                .outbox
                .get(id)
                .ok_or_else(|| AppError::coded("MESH_MESSAGE_NOT_FOUND", "Message expired"))?;
            if entry.status.is_terminal() {
                return Ok(WaitResult {
                    timed_out: false,
                    entry,
                });
            }
            if tokio::time::Instant::now() >= deadline {
                return Ok(WaitResult {
                    timed_out: true,
                    entry,
                });
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    }

    /// 远程状态用缓存的端点；只有调用失败才在下一轮重新解析（探测 + 持有证明）。
    async fn fetch_status(
        &self,
        entry: &OutboxEntry,
        cached: &mut Option<DeviceEndpoint>,
    ) -> AppResult<MeshMessage> {
        if entry.device_id == LOCAL_DEVICE {
            return self.inbound_message(&entry.bot_id, &entry.id);
        }
        if self.peers.devices().get(&entry.device_id).is_none() {
            return Err(AppError::coded(
                "MESH_PEER_NOT_FOUND",
                "Computer no longer paired",
            ));
        }
        let endpoint = match cached.take() {
            Some(endpoint) => endpoint,
            None => self.resolve(&entry.device_id).await?,
        };
        let path = format!(
            "/api/bots/{}/messages/{}",
            urlencoding::encode(&entry.bot_id),
            urlencoding::encode(&entry.id)
        );
        let value = http::get(&endpoint, &path)
            .await
            .map_err(|e| e.into_app_error())?;
        *cached = Some(endpoint);
        serde_json::from_value(value)
            .map_err(|e| AppError::coded("MESH_PEER_ERROR", format!("Bad status payload: {e}")))
    }

    /// Bounded: `endpoint()` waits at most its resolve limit for the lookup.
    async fn resolve(&self, device_id: &str) -> AppResult<DeviceEndpoint> {
        self.peers.endpoint(device_id).await
    }

    /// Holds the hosted-work ticket until the entry is terminal, removed or
    /// the absolute deadline passes (then it is published as timed out).
    async fn track(
        self: Arc<Self>,
        id: String,
        _work: Option<crate::services::hosted_work::WorkTicket>,
    ) {
        let deadline = tokio::time::Instant::now() + TRACK_LIMIT;
        if tokio::time::timeout_at(deadline, self.clone().poll_replies(id.clone(), deadline))
            .await
            .is_ok()
        {
            return;
        }
        let Some(entry) = self.outbox.get(&id).filter(|e| !e.status.is_terminal()) else {
            return;
        };
        let next = fail(
            entry,
            &AppError::coded("MESH_REPLY_TIMEOUT", "No reply in time"),
        );
        if self.outbox.replace_if_present(&id, next.clone()) {
            self.emit(OUTBOX_CHANGED_EVENT, next);
        }
    }

    async fn poll_replies(self: Arc<Self>, id: String, deadline: tokio::time::Instant) {
        let mut failures = 0;
        let mut endpoint: Option<DeviceEndpoint> = None;
        let mut delay = POLL_MIN;
        loop {
            tokio::time::sleep(delay).await;
            let Some(entry) = self.outbox.get(&id) else {
                return;
            };
            let next = match self.fetch_status(&entry, &mut endpoint).await {
                Ok(message) => {
                    failures = 0;
                    apply_status(entry.clone(), &message)
                }
                Err(error) => {
                    failures += 1;
                    if failures < MAX_POLL_FAILURES
                        && error.code() != Some("MESH_MESSAGE_NOT_FOUND")
                    {
                        delay = next_poll_delay(delay, false);
                        continue;
                    }
                    warn!(id = %id, error = %error, "bot mesh: reply tracking gave up");
                    fail(entry.clone(), &error)
                }
            };
            let next = if tokio::time::Instant::now() >= deadline && !next.status.is_terminal() {
                fail(
                    next,
                    &AppError::coded("MESH_REPLY_TIMEOUT", "No reply in time"),
                )
            } else {
                next
            };
            let changed = next != entry;
            // 只覆盖仍在发件箱里的条目：用户在轮询期间清掉的不复活。
            if changed && !self.outbox.replace_if_present(&id, next.clone()) {
                return;
            }
            if changed {
                self.emit(OUTBOX_CHANGED_EVENT, next.clone());
            }
            if next.status.is_terminal() {
                return;
            }
            delay = next_poll_delay(delay, changed);
        }
    }

    /// 处理一条待审批（本机主人代批 / 发起方审批）。本机 Bot 直接答；远程 Bot 经
    /// 对方 `/api/acp/chats/bot-{id}/permission`（来源记为本机设备名）。
    pub async fn respond_permission(
        &self,
        device_id: &str,
        bot_id: &str,
        request_key: String,
        option_id: Option<String>,
    ) -> AppResult<()> {
        let chat_id = bot_chat_id(bot_id);
        if is_local(Some(device_id)) {
            return self
                .acp
                .respond_permission_by(&chat_id, request_key, option_id, "desktop")
                .await;
        }
        let endpoint: DeviceEndpoint = self.peers.endpoint(device_id).await?;
        http::post(
            &endpoint,
            &format!(
                "/api/acp/chats/{}/permission",
                urlencoding::encode(&chat_id)
            ),
            &json!({"requestKey": request_key, "optionId": option_id}),
        )
        .await
        .map(|_| ())
        .map_err(|e| e.into_app_error())
    }
}

/// 下一条消息的接力信息。
#[derive(Debug, Clone, PartialEq)]
pub struct Hop {
    pub trace_id: String,
    pub hops: u32,
    pub relay: Option<MeshRelay>,
}

/// 接力规则（纯函数）：调用方 Bot 正在服务组网消息 → 沿用 trace、hops+1、原始来源
/// 与链路策略；否则开新 trace，人经手机 / 已配对设备代发时原始来源就是它。
pub fn plan_hop(inherited: Option<super::ActiveTrace>, sender: &Sender) -> Hop {
    match inherited {
        Some(active) => Hop {
            trace_id: active.trace_id,
            hops: active.hops + 1,
            relay: active.relay,
        },
        None => Hop {
            trace_id: trace::new_trace_id(),
            hops: u32::from(sender.agent),
            relay: is_remote_origin(&sender.label).then(|| MeshRelay {
                origin: sender.label.clone(),
                ..Default::default()
            }),
        },
    }
}

/// 有变化回到最短间隔，否则翻倍直到上限。
fn next_poll_delay(current: Duration, changed: bool) -> Duration {
    if changed {
        POLL_MIN
    } else {
        (current * 2).min(POLL_MAX)
    }
}

/// 发往对端的请求体（`InboundRequest` 只实现了 Deserialize）。
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RemoteBody<'a> {
    text: &'a str,
    prompt_id: Option<&'a str>,
    trace_id: Option<&'a str>,
    hops: Option<u32>,
    from: &'a MeshFrom,
    /// 原始来源与链路策略：对端取它与自身策略中更严的一档。
    #[serde(skip_serializing_if = "Option::is_none")]
    relay: Option<&'a MeshRelay>,
}

impl<'a> From<&'a InboundRequest> for RemoteBody<'a> {
    fn from(request: &'a InboundRequest) -> Self {
        Self {
            text: &request.text,
            prompt_id: request.prompt_id.as_deref(),
            trace_id: request.trace_id.as_deref(),
            hops: request.hops,
            from: &request.from,
            relay: request.relay.as_ref(),
        }
    }
}

/// 把对端 / 本机的消息状态套到发件上；没变化时原样返回（不刷新 updatedAt，不发事件）。
pub fn apply_status(entry: OutboxEntry, message: &MeshMessage) -> OutboxEntry {
    let mut next = entry.clone();
    next.status = message.status;
    next.reply = message.reply.clone();
    next.error = message.error.clone();
    next.pending_permissions = message.pending_permissions.clone();
    if next != entry {
        next.updated_at = now_ms();
    }
    next
}

fn fail(mut entry: OutboxEntry, error: &AppError) -> OutboxEntry {
    entry.status = MeshMessageStatus::Failed;
    entry.error = Some(MeshError {
        code: error.code().unwrap_or("MESH_ERROR").to_string(),
        message: error.message().to_string(),
    });
    entry.pending_permissions.clear();
    entry.updated_at = now_ms();
    entry
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::hosted_work::HostedWork;
    use std::sync::atomic::{AtomicBool, Ordering};

    /// A credential store whose reads hang while `stall` is set.
    /// Reads of the harness device hang while `stall` is set; `healthy`
    /// devices answer after a short delay. Every read is counted per device.
    #[derive(Default)]
    struct StallingTokens {
        stall: AtomicBool,
        entered: AtomicBool,
        healthy: std::sync::Mutex<Vec<String>>,
        gets: std::sync::Mutex<std::collections::HashMap<String, usize>>,
    }

    impl StallingTokens {
        fn gets(&self, id: &str) -> usize {
            self.gets.lock().unwrap().get(id).copied().unwrap_or(0)
        }
    }

    /// Panic-safe release of stalled lookup threads.
    struct Unstall(Arc<StallingTokens>);

    impl Drop for Unstall {
        fn drop(&mut self) {
            self.0.stall.store(false, Ordering::SeqCst);
        }
    }

    impl crate::services::DeviceTokenStore for StallingTokens {
        fn set(&self, _: &str, _: &str) -> anyhow::Result<()> {
            Ok(())
        }
        fn get(&self, id: &str) -> anyhow::Result<Option<String>> {
            *self.gets.lock().unwrap().entry(id.into()).or_default() += 1;
            if self.healthy.lock().unwrap().iter().any(|h| h == id) {
                std::thread::sleep(Duration::from_millis(100));
                return Ok(Some("token".into()));
            }
            self.entered.store(true, Ordering::SeqCst);
            while self.stall.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(10));
            }
            Ok(Some("token".into()))
        }
        fn delete(&self, _: &str) -> anyhow::Result<()> {
            Ok(())
        }
    }

    struct Harness {
        mesh: Arc<BotMeshService>,
        tokens: Arc<StallingTokens>,
        work: HostedWork,
        device: String,
        /// Attached follower database (kept alive here; the directory holds it weakly).
        db: Option<Arc<crate::repository::Database>>,
    }

    fn harness(dir: &std::path::Path, follower: bool) -> Harness {
        use crate::models::{DeviceAddRequest, DeviceConnection};
        use crate::services::{
            AcpChatService, BotService, DeviceService, DeviceTokenService, SshConnectionService,
            SshCredentialService, SshMachineService,
        };
        let paths = Arc::new(crate::utils::AppPaths::with_config_dir(
            dir.join("config"),
            Some(dir.join("data").to_string_lossy().into_owned()),
        ));
        let acp = Arc::new(AcpChatService::new_daemon(
            paths.data_dir().join("agent-chats"),
        ));
        let bots = Arc::new(BotService::new(
            dir.join("bots"),
            acp.clone(),
            paths.clone(),
        ));
        let tokens = Arc::new(StallingTokens::default());
        let credentials = Arc::new(SshCredentialService::new_memory());
        let devices = Arc::new(DeviceService::new(
            dir.join("devices.json"),
            tokens.clone(),
            Arc::new(SshMachineService::new(
                dir.join("ssh-machines.json"),
                credentials.clone(),
            )),
            Arc::new(SshConnectionService::new(
                credentials,
                dir.join("ssh-known-hosts"),
            )),
        ));
        let device = devices
            .add(DeviceAddRequest {
                name: "Peer".into(),
                connection: DeviceConnection::Direct {
                    base_url: "http://127.0.0.1:9".into(),
                },
                token: None,
            })
            .unwrap()
            .id;
        let db = follower.then(|| {
            let path = dir.join("mesh.db");
            drop(crate::repository::Database::new(path.clone()).unwrap());
            Arc::new(
                crate::repository::Database::open_follower(
                    &path,
                    crate::repository::daemon_follower_window(),
                )
                .unwrap()
                .database,
            )
        });
        let peers = Arc::new(crate::services::DeviceDirectory::follower(devices));
        if let Some(db) = &db {
            peers.attach(db);
        }
        let mesh = Arc::new(BotMeshService::new(
            crate::services::bot_service::BotRuntime {
                runtime: tokio::runtime::Handle::current(),
                events: Arc::new(crate::events::NoopEmitter),
                prepare_dsh: None,
            },
            bots,
            acp,
            peers,
            Arc::new(DeviceTokenService::in_data_dir(paths.data_dir())),
        ));
        let work = HostedWork::default();
        mesh.set_hosted_work(work.clone());
        Harness {
            mesh,
            tokens,
            work,
            device,
            db,
        }
    }

    async fn healthy_peer() -> String {
        use axum::{routing::get, Json, Router};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let app = Router::new()
            .route("/api/health", get(|| async { Json(json!({"ok": true})) }))
            .route(
                "/api/bots",
                get(|| async { Json(json!([{"id": "r1", "name": "Remote"}])) }),
            );
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        url
    }

    fn add_healthy(h: &Harness, url: &str, name: &str) -> String {
        let id = h
            .mesh
            .peers()
            .devices()
            .add(crate::models::DeviceAddRequest {
                name: name.into(),
                connection: crate::models::DeviceConnection::Direct {
                    base_url: url.into(),
                },
                token: None,
            })
            .unwrap()
            .id;
        h.tokens.healthy.lock().unwrap().push(id.clone());
        id
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_stalled_peer_holds_one_lookup_thread_and_spares_healthy_peers() {
        let dir = tempfile::tempdir().unwrap();
        let h = harness(dir.path(), false);
        h.tokens.stall.store(true, Ordering::SeqCst);
        let _unstall = Unstall(h.tokens.clone());
        let url = healthy_peer().await;
        let healthy = add_healthy(&h, &url, "Healthy");
        for _ in 0..5 {
            let error = h.mesh.resolve(&h.device).await.unwrap_err();
            assert!(error.message().contains("Timed out"), "{error:?}");
        }
        assert!(h.tokens.entered.load(Ordering::SeqCst));
        assert_eq!(
            h.tokens.gets(&h.device),
            1,
            "later lookups joined the stalled one"
        );
        assert_eq!(h.mesh.resolve(&healthy).await.unwrap().base_url, url);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn contacts_with_many_healthy_peers_marks_none_offline() {
        let dir = tempfile::tempdir().unwrap();
        let h = harness(dir.path(), false);
        let url = healthy_peer().await;
        let ids: Vec<String> = (0..6)
            .map(|i| add_healthy(&h, &url, &format!("Peer {i}")))
            .collect();
        let view = h.mesh.contacts(true, false).await;
        for id in &ids {
            let group = view.groups.iter().find(|g| &g.device_id == id).unwrap();
            assert!(group.online, "{id}: {:?}", group.error);
        }
    }

    fn remote(h: &Harness, prompt: &str) -> (SendRequest, Sender) {
        (
            SendRequest {
                device_id: Some(h.device.clone()),
                bot_id: "remote-bot".into(),
                text: "hi".into(),
                prompt_id: Some(prompt.into()),
            },
            Sender {
                label: "desktop".into(),
                caller_bot: None,
                agent: false,
            },
        )
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_blocked_follower_record_read_does_not_hold_hosted_work() {
        let dir = tempfile::tempdir().unwrap();
        let h = harness(dir.path(), true);
        let db = h.db.clone().unwrap();
        let (locked_tx, locked) = std::sync::mpsc::channel();
        let (release, release_rx) = std::sync::mpsc::channel::<()>();
        let holder = std::thread::Builder::new()
            .spawn(move || {
                db.follower_read(|_| {
                    locked_tx.send(()).unwrap();
                    let _ = release_rx.recv();
                    Ok(())
                })
            })
            .unwrap();
        locked.recv().unwrap();
        let (request, sender) = remote(&h, "p3");
        let mesh = h.mesh.clone();
        let sending = tokio::spawn(async move { mesh.send(request, sender).await });
        let outcome = tokio::time::timeout(Duration::from_secs(3), sending).await;
        let inflight = h.work.inflight();
        release.send(()).unwrap();
        holder.join().unwrap().unwrap();
        let sent = outcome.expect("resolution is bounded while the follower is held");
        let error = sent.unwrap().unwrap_err();
        assert_eq!(error.code(), Some("MESH_PEER_UNREACHABLE"));
        assert!(error.message().contains("Timed out"), "{error:?}");
        assert_eq!(inflight, 0, "released before the follower connection");
    }

    #[test]
    fn runtime_teardown_does_not_wait_for_a_stalled_lookup() {
        let dir = tempfile::tempdir().unwrap();
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let h = runtime.block_on(async { harness(dir.path(), false) });
        h.tokens.stall.store(true, Ordering::SeqCst);
        let (request, sender) = remote(&h, "p4");
        let mesh = h.mesh.clone();
        runtime.spawn(async move {
            let _ = mesh.send(request, sender).await;
        });
        let started = std::time::Instant::now();
        while !h.tokens.entered.load(Ordering::SeqCst) {
            assert!(started.elapsed() < Duration::from_secs(3), "lookup started");
            std::thread::sleep(Duration::from_millis(5));
        }
        // The lookup stays stalled for the whole teardown.
        let (dropped_tx, dropped) = std::sync::mpsc::channel();
        std::thread::Builder::new()
            .spawn(move || {
                drop(runtime);
                let _ = dropped_tx.send(());
            })
            .unwrap();
        let returned = dropped.recv_timeout(Duration::from_secs(3)).is_ok();
        h.tokens.stall.store(false, Ordering::SeqCst);
        assert!(returned, "runtime drop waited for a stalled address lookup");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_stalled_endpoint_lookup_at_send_releases_hosted_work() {
        let dir = tempfile::tempdir().unwrap();
        let h = harness(dir.path(), false);
        h.tokens.stall.store(true, Ordering::SeqCst);
        let _unstall = Unstall(h.tokens.clone());
        let request = SendRequest {
            device_id: Some(h.device.clone()),
            bot_id: "remote-bot".into(),
            text: "hi".into(),
            prompt_id: Some("p1".into()),
        };
        let sender = Sender {
            label: "desktop".into(),
            caller_bot: None,
            agent: false,
        };
        let sent = tokio::time::timeout(Duration::from_secs(3), h.mesh.send(request, sender))
            .await
            .expect("endpoint resolution is bounded");
        let error = sent.unwrap_err();
        assert_eq!(error.code(), Some("MESH_PEER_UNREACHABLE"));
        assert!(error.message().contains("Timed out"), "{error:?}");
        assert!(h.tokens.entered.load(Ordering::SeqCst));
        assert_eq!(h.work.inflight(), 0);
        assert!(h.mesh.outbox_entry("p1").is_none());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_stalled_status_lookup_ends_tracking_at_the_absolute_deadline() {
        let dir = tempfile::tempdir().unwrap();
        let h = harness(dir.path(), false);
        h.tokens.stall.store(true, Ordering::SeqCst);
        let _unstall = Unstall(h.tokens.clone());
        let entry = OutboxEntry {
            id: "p2".into(),
            device_id: h.device.clone(),
            device_name: "Peer".into(),
            bot_id: "remote-bot".into(),
            bot_name: "Remote".into(),
            text: "hi".into(),
            trace_id: "t".into(),
            hops: 0,
            sender: "desktop".into(),
            status: MeshMessageStatus::Queued,
            reply: None,
            error: None,
            pending_permissions: Vec::new(),
            created_at: 0,
            updated_at: 0,
        };
        h.mesh.outbox.insert(entry.id.clone(), entry);
        let ticket = h.work.admit().unwrap();
        tokio::spawn(h.mesh.clone().track("p2".into(), Some(ticket)));
        let work = h.work.clone();
        tokio::time::timeout(Duration::from_secs(3), async {
            while work.inflight() != 0 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("tracking ends at its deadline despite stalled lookups");
        let finished = h.mesh.outbox_entry("p2").unwrap();
        assert_eq!(finished.status, MeshMessageStatus::Failed);
        assert_eq!(
            finished.error.map(|e| e.code).as_deref(),
            Some("MESH_REPLY_TIMEOUT")
        );
    }

    #[test]
    fn local_device_ids() {
        assert!(is_local(None));
        assert!(is_local(Some("")));
        assert!(is_local(Some("local")));
        assert!(!is_local(Some("dev-1")));
    }

    #[test]
    fn remote_body_carries_trace_and_hops() {
        let request = InboundRequest {
            text: "hi".into(),
            prompt_id: Some("p".into()),
            trace_id: Some("t".into()),
            hops: Some(2),
            from: MeshFrom {
                bot: Some("b".into()),
                ..Default::default()
            },
            relay: Some(MeshRelay {
                origin: "mobile".into(),
                policy: Some(super::super::RemotePolicy::AskOrigin),
                allow_kinds: vec![],
            }),
        };
        let value = serde_json::to_value(RemoteBody::from(&request)).unwrap();
        assert_eq!(value["traceId"], "t");
        assert_eq!(value["hops"], 2);
        assert_eq!(value["from"]["bot"], "b");
        assert_eq!(value["relay"]["origin"], "mobile");
        assert_eq!(value["relay"]["policy"], "ask_origin");
        // 对端按同一形状解析回来。
        let parsed = super::super::deliver::parse_inbound(value).unwrap();
        assert_eq!(parsed.relay, request.relay);
    }

    #[test]
    fn relayed_hops_keep_the_remote_origin_and_policy() {
        let bot_sender = Sender {
            label: "bot:a".into(),
            caller_bot: Some("a".into()),
            agent: true,
        };
        // Bot A 正在服务手机发来的消息（ask_origin）→ 转给 Bot B 时原始来源与策略沿用。
        let chain = MeshRelay {
            origin: "mobile".into(),
            policy: Some(super::super::RemotePolicy::AskOrigin),
            allow_kinds: vec![],
        };
        let hop = plan_hop(
            Some(super::super::ActiveTrace {
                prompt_id: "p".into(),
                trace_id: "tr-1".into(),
                hops: 1,
                relay: Some(chain.clone()),
            }),
            &bot_sender,
        );
        assert_eq!(hop.trace_id, "tr-1");
        assert_eq!(hop.hops, 2);
        assert_eq!(hop.relay, Some(chain));
        // 本机桌面上的 Bot 自发：新 trace、1 跳、无远程来源。
        let fresh = plan_hop(None, &bot_sender);
        assert_eq!(fresh.hops, 1);
        assert!(fresh.relay.is_none());
        // 手机经本机代发给其他电脑：来源随请求带过去。
        let phone = Sender {
            label: "mobile".into(),
            caller_bot: None,
            agent: false,
        };
        let hop = plan_hop(None, &phone);
        assert_eq!(hop.hops, 0);
        assert_eq!(hop.relay.unwrap().origin, "mobile");
    }

    #[test]
    fn poll_delay_backs_off_and_resets_on_change() {
        assert_eq!(next_poll_delay(POLL_MIN, false), POLL_MIN * 2);
        assert_eq!(next_poll_delay(POLL_MAX, false), POLL_MAX);
        assert_eq!(next_poll_delay(Duration::from_secs(8), false), POLL_MAX);
        assert_eq!(next_poll_delay(POLL_MAX, true), POLL_MIN);
    }
}
