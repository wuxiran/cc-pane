//! 手机推送（iOS APNs）：登记 + 服务端会话状态监视 + 发送。
//!
//! - `store`：`<data_dir>/push/registrations.json`，登记绑在已配对设备令牌上；
//! - `watcher`：拉 `get_all_status()` 快照比对相位，产出「做完 / 等输入 / 退出」事件；
//! - `policy`：按手机上报的关注范围筛选（编排 worker 冒泡到 master），每台手机限流合并；
//! - `apns`：HTTP/2 + ES256 JWT 发送器，配置见 `apns.rs` 模块文档。
//!
//! 没有 APNs 配置时登记照常受理（手机拿到开发者账号签名前也能先登记），监视器不启动，
//! 启动日志里写明原因。

pub mod apns;
pub mod policy;
pub mod store;
pub mod watcher;

use std::path::Path;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use cc_panes_core::models::task_binding::TaskBindingQuery;
use cc_panes_core::services::{
    DeviceTokenService, LaunchHistoryService, TaskBindingService, TerminalBackend,
};

use self::apns::{ApnsClient, ConfigError, Notification, SendOutcome};
use self::policy::{Candidate, CandidateKind, Coalescer, Outgoing, SessionGraph};
use self::store::{PushRegistration, PushStore};
use self::watcher::{PushEvent, TransitionTracker};

pub const PUSH_DIR: &str = "push";
const POLL_INTERVAL: Duration = Duration::from_secs(3);

pub struct PushHub {
    pub store: PushStore,
    apns: Option<ApnsClient>,
}

static HUB: OnceLock<Arc<PushHub>> = OnceLock::new();

pub fn hub() -> Option<&'static Arc<PushHub>> {
    HUB.get()
}

impl PushHub {
    pub fn apns_configured(&self) -> bool {
        self.apns.is_some()
    }
}

/// 启动时调用：建登记存储、读 APNs 配置；配置齐全时起监视任务。须在 tokio 运行时内调用。
pub fn init(
    data_dir: &Path,
    backend: Arc<dyn TerminalBackend>,
    launch_history: Arc<LaunchHistoryService>,
    device_tokens: Arc<DeviceTokenService>,
    task_bindings: Arc<TaskBindingService>,
) {
    let push_dir = data_dir.join(PUSH_DIR);
    let store = PushStore::in_dir(&push_dir);
    let apns = match apns::load_config(&push_dir, |name| std::env::var(name).ok()) {
        Ok(config) => match ApnsClient::new(&config) {
            Ok(client) => {
                tracing::info!(key_id = %config.key_id, "APNs push enabled");
                Some(client)
            }
            Err(error) => {
                tracing::warn!(%error, "APNs push disabled: key could not be loaded");
                None
            }
        },
        Err(ConfigError::Missing) => {
            tracing::info!(
                config = %push_dir.join(apns::CONFIG_FILE).display(),
                "APNs push disabled: no APNs key configured (registrations are still accepted)"
            );
            None
        }
        Err(ConfigError::Invalid(error)) => {
            tracing::warn!(%error, "APNs push disabled: invalid APNs config");
            None
        }
    };
    let hub = Arc::new(PushHub { store, apns });
    if HUB.set(hub.clone()).is_err() {
        return;
    }
    if hub.apns.is_some() {
        tokio::spawn(run_watcher(Services {
            hub,
            backend,
            launch_history,
            device_tokens,
            task_bindings,
        }));
    }
}

struct Services {
    hub: Arc<PushHub>,
    backend: Arc<dyn TerminalBackend>,
    launch_history: Arc<LaunchHistoryService>,
    device_tokens: Arc<DeviceTokenService>,
    task_bindings: Arc<TaskBindingService>,
}

async fn run_watcher(services: Services) {
    let mut tracker = TransitionTracker::new();
    let mut coalescer = Coalescer::new();
    let mut interval = tokio::time::interval(POLL_INTERVAL);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        interval.tick().await;
        let poll_backend = services.backend.clone();
        let statuses =
            match tokio::task::spawn_blocking(move || poll_backend.get_all_status()).await {
                Ok(Ok(statuses)) => statuses,
                Ok(Err(error)) => {
                    tracing::debug!(%error, "push watcher: status poll failed");
                    continue;
                }
                Err(_) => continue,
            };
        let now = Instant::now();
        let now_ms = u64::try_from(chrono::Utc::now().timestamp_millis()).unwrap_or(0);
        let events = tracker.observe(now, now_ms, &statuses);
        let registrations = services.hub.store.list();
        if !events.is_empty() && !registrations.is_empty() {
            let graph = build_graph(&services, &events).await;
            for event in &events {
                let Some(candidate) = policy::route(event, &graph) else {
                    continue;
                };
                for registration in &registrations {
                    if policy::wants(registration.watch.as_ref(), &candidate, &graph) {
                        coalescer.offer(&registration.device_token, candidate.clone());
                    }
                }
            }
        }
        for (device_token, outgoing) in coalescer.drain(now) {
            let Some(registration) = registrations
                .iter()
                .find(|r| r.device_token == device_token)
            else {
                coalescer.forget(&device_token);
                continue;
            };
            let notification = describe(&services, &outgoing).await;
            if !deliver(&services, registration, &notification).await {
                coalescer.forget(&device_token);
            }
        }
    }
}

/// 这批事件涉及的会话关系：编排父子（最近的任务绑定）+ resume id（启动记录）。
async fn build_graph(services: &Services, events: &[PushEvent]) -> SessionGraph {
    let task_bindings = services.task_bindings.clone();
    let launch_history = services.launch_history.clone();
    let sessions: Vec<String> = events.iter().map(|e| e.session_id.clone()).collect();
    tokio::task::spawn_blocking(move || {
        let mut graph = SessionGraph::default();
        let bindings = task_bindings
            .query(TaskBindingQuery {
                limit: Some(500),
                ..TaskBindingQuery::default()
            })
            .map(|result| result.items)
            .unwrap_or_default();
        let session_of_binding: std::collections::HashMap<&str, &str> = bindings
            .iter()
            .filter_map(|b| Some((b.id.as_str(), b.session_id.as_deref()?)))
            .collect();
        for binding in &bindings {
            let envelope = binding
                .metadata
                .as_ref()
                .and_then(|metadata| metadata.get("dispatchEnvelope"));
            let field = |name: &str| {
                envelope
                    .and_then(|e| e.get(name))
                    .and_then(|v| v.as_str())
                    .filter(|v| !v.is_empty())
            };
            let parent_binding = field("parentBindingId").or(binding.parent_id.as_deref());
            let has_parent = parent_binding.is_some()
                || ["parentSessionId", "parentTabId", "parentChatId"]
                    .iter()
                    .any(|name| field(name).is_some());
            let Some(worker_session) = binding.session_id.as_deref() else {
                continue;
            };
            if !has_parent {
                continue;
            }
            graph.workers.insert(worker_session.to_string());
            // master 的 PTY：信封里记的 parentSessionId 优先，其次父绑定当前的会话
            let master = field("parentSessionId")
                .or_else(|| parent_binding.and_then(|id| session_of_binding.get(id).copied()));
            if let Some(master) = master.filter(|m| *m != worker_session) {
                graph
                    .master_of
                    .insert(worker_session.to_string(), master.to_string());
                graph.masters.insert(master.to_string());
            }
        }
        for session in sessions {
            if let Some(resume) = launch_history
                .find_by_pty_session_id(&session)
                .ok()
                .flatten()
                .and_then(|record| record.resume_session_id)
            {
                graph.resume_of.insert(session, resume);
            }
        }
        graph
    })
    .await
    .unwrap_or_default()
}

/// 一条（或合并后的）推送的文案。
async fn describe(services: &Services, outgoing: &Outgoing) -> Notification {
    let instance_id = services.device_tokens.instance_id();
    let (lead, sessions) = match outgoing {
        Outgoing::Single(candidate) => (candidate, 1),
        Outgoing::Summary { lead, sessions } => (lead, *sessions),
    };
    let launch_history = services.launch_history.clone();
    let session_id = lead.session_id.clone();
    let record = tokio::task::spawn_blocking(move || {
        launch_history
            .find_by_pty_session_id(&session_id)
            .ok()
            .flatten()
    })
    .await
    .ok()
    .flatten();
    let name = notification_title(
        record.as_ref().map(|r| r.project_name.as_str()),
        record.as_ref().map(|r| r.cli_tool.as_str()),
    );
    let (title, body, category) = candidate_text(lead, &name);
    let (title, body) = if sessions > 1 {
        (
            format!("{sessions} 个会话有更新"),
            format!("{title}：{body}"),
        )
    } else {
        (title, body)
    };
    Notification {
        title,
        body,
        session_id: lead.session_id.clone(),
        category: category.to_string(),
        computer_instance_id: instance_id,
        extra: None,
        content_available: false,
    }
}

/// 单条候选的（标题，正文，分类）。worker 冒泡：「编排 · X」「N 个 worker 等你处理」。
fn candidate_text(candidate: &Candidate, name: &str) -> (String, String, &'static str) {
    match &candidate.kind {
        CandidateKind::Own(kind) => (name.to_string(), kind.body(), kind.category()),
        CandidateKind::Workers { failed, count } => (
            format!("编排 · {name}"),
            if *failed {
                format!("{count} 个 worker 出错了")
            } else {
                format!("{count} 个 worker 等你处理")
            },
            if *failed { "exited" } else { "waiting" },
        ),
    }
}

/// 标题：项目名 · CLI（启动记录里查），查不到用通用名。
pub fn notification_title(project: Option<&str>, cli_tool: Option<&str>) -> String {
    let project = project.map(str::trim).filter(|p| !p.is_empty());
    let cli = cli_tool.map(str::trim).filter(|c| !c.is_empty());
    match (project, cli) {
        (Some(project), Some(cli)) => format!("{project} · {cli}"),
        (Some(project), None) => project.to_string(),
        (None, Some(cli)) => cli.to_string(),
        (None, None) => "CC-Panes 会话".to_string(),
    }
}

/// 文件传输推送的文案（docs/119）：标题「<电脑名> 发来文件」，正文「<文件名> · <大小>」，有附言另起一行。
pub fn transfer_notification(
    record: &cc_panes_core::models::transfer::TransferRecord,
    computer_name: Option<&str>,
    computer_instance_id: Option<String>,
) -> Notification {
    let computer = computer_name
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .unwrap_or("电脑");
    let mut body = format!(
        "{} · {}",
        record.file_name,
        cc_panes_core::models::transfer::human_size(record.size)
    );
    if let Some(note) = record.note.as_deref().filter(|n| !n.is_empty()) {
        body.push('\n');
        body.push_str(note);
    }
    let mut extra = serde_json::Map::new();
    extra.insert("type".into(), "transfer".into());
    extra.insert("transferId".into(), record.id.clone().into());
    Notification {
        title: format!("{computer} 发来文件"),
        body,
        session_id: String::new(),
        category: "transfer".to_string(),
        computer_instance_id,
        extra: Some(extra),
        content_available: true,
    }
}

/// 把一条 toPhone 传输推给目标设备（或全部已登记设备）。返回实际送达的登记数。
/// 没配 APNs / 推送未初始化时返回 None（调用方不要标记已推送，等配置好也不补推旧的）。
pub async fn push_transfer(
    device_tokens: &DeviceTokenService,
    record: &cc_panes_core::models::transfer::TransferRecord,
) -> Option<usize> {
    let hub = hub()?;
    let apns = hub.apns.as_ref()?;
    let paired: std::collections::HashSet<String> =
        device_tokens.list().into_iter().map(|r| r.id).collect();
    let notification = transfer_notification(
        record,
        sysinfo::System::host_name().as_deref(),
        device_tokens.instance_id(),
    );
    let mut delivered = 0;
    for registration in hub.store.list() {
        if !paired.contains(&registration.device_id) {
            continue;
        }
        if record
            .target_device_id
            .as_deref()
            .is_some_and(|target| target != registration.device_id)
        {
            continue;
        }
        if apns
            .default_bundle_id
            .as_deref()
            .is_some_and(|bundle| bundle != registration.bundle_id)
        {
            continue;
        }
        match apns
            .send(
                registration.environment,
                &registration.device_token,
                &registration.bundle_id,
                &notification,
            )
            .await
        {
            SendOutcome::Delivered => delivered += 1,
            SendOutcome::TokenInvalid => {
                let _ = hub.store.remove_token(&registration.device_token);
            }
            SendOutcome::Failed(error) => {
                tracing::warn!(%error, transfer = %record.id, "APNs transfer push failed");
            }
        }
    }
    Some(delivered)
}

/// 发给一台手机。返回 false = 这条登记已不可用（令牌作废 / 设备解绑 / bundle 不符），队列可以丢掉。
async fn deliver(
    services: &Services,
    registration: &PushRegistration,
    notification: &Notification,
) -> bool {
    let hub = &services.hub;
    let Some(apns) = hub.apns.as_ref() else {
        return false;
    };
    // 设备令牌被吊销的登记不再推（登记里存的是令牌记录 id）
    let paired = services
        .device_tokens
        .list()
        .into_iter()
        .any(|r| r.id == registration.device_id);
    if !paired {
        return false;
    }
    // 配置里写了 bundleId 时只推这个 App（APNs 密钥属于这个 App 的团队）
    if apns
        .default_bundle_id
        .as_deref()
        .is_some_and(|bundle| bundle != registration.bundle_id)
    {
        return false;
    }
    match apns
        .send(
            registration.environment,
            &registration.device_token,
            &registration.bundle_id,
            notification,
        )
        .await
    {
        SendOutcome::Delivered => true,
        SendOutcome::TokenInvalid => {
            tracing::info!(
                token = %store::token_hint(&registration.device_token),
                "APNs token no longer valid; removing registration"
            );
            let _ = hub.store.remove_token(&registration.device_token);
            false
        }
        SendOutcome::Failed(error) => {
            tracing::warn!(%error, "APNs send failed");
            true
        }
    }
}

#[cfg(test)]
mod tests {
    use super::policy::{Candidate, CandidateKind};
    use super::watcher::PushEventKind;
    use super::{candidate_text, notification_title, transfer_notification};

    #[test]
    fn worker_bubble_text_names_the_master() {
        let bubble = Candidate {
            session_id: "m".into(),
            kind: CandidateKind::Workers {
                failed: false,
                count: 2,
            },
        };
        assert_eq!(
            candidate_text(&bubble, "cc-pane · claude"),
            (
                "编排 · cc-pane · claude".to_string(),
                "2 个 worker 等你处理".to_string(),
                "waiting"
            )
        );
        let own = Candidate {
            session_id: "s".into(),
            kind: CandidateKind::Own(PushEventKind::TurnFinished),
        };
        assert_eq!(candidate_text(&own, "x").1, "做完了");
    }

    #[test]
    fn transfer_notification_text_and_fields() {
        use cc_panes_core::models::transfer::{TransferDirection, TransferRecord, TransferSender};
        let record = TransferRecord {
            id: "t-9".into(),
            direction: TransferDirection::ToPhone,
            file_name: "report.pdf".into(),
            size: 2048,
            mime_type: "application/pdf".into(),
            path: "/tmp/report.pdf".into(),
            note: Some("周报".into()),
            sender: TransferSender::Agent,
            sender_label: None,
            target_device_id: None,
            source_device_id: None,
            session_id: None,
            created_at: 0,
            expires_at: 1,
            source_mtime: None,
            delivered_to: vec![],
            pushed_at: None,
        };
        let n = transfer_notification(&record, Some("mac-mini"), Some("inst".into()));
        assert_eq!(n.title, "mac-mini 发来文件");
        assert_eq!(n.body, "report.pdf · 2.0 KB\n周报");
        assert!(n.session_id.is_empty());
        assert!(n.content_available);
        let extra = n.extra.unwrap();
        assert_eq!(extra["type"], "transfer");
        assert_eq!(extra["transferId"], "t-9");
        assert_eq!(
            transfer_notification(&record, None, None).title,
            "电脑 发来文件"
        );
    }

    #[test]
    fn title_prefers_project_and_cli() {
        assert_eq!(
            notification_title(Some("cc-pane"), Some("claude")),
            "cc-pane · claude"
        );
        assert_eq!(notification_title(Some("cc-pane"), Some(" ")), "cc-pane");
        assert_eq!(notification_title(None, None), "CC-Panes 会话");
    }
}
