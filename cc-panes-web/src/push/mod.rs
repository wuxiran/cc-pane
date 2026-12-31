//! 手机推送（iOS APNs）：登记 + 服务端会话状态监视 + 发送。
//!
//! - `store`：`<data_dir>/push/registrations.json`，登记绑在已配对设备令牌上；
//! - `watcher`：拉 `get_all_status()` 快照比对相位，产出「做完 / 等输入 / 退出」事件；
//! - `chats`：拉桌面 app 的 Agent 对话列表，产出「等审批 / 等回答 / 做完 / 退出」；
//! - `policy`：按手机上报的关注范围筛选（编排 worker 冒泡到 master），每台手机限流合并；
//! - `apns`：HTTP/2 + ES256 JWT 发送器，配置见 `apns.rs` 模块文档。
//!
//! 没有 APNs 配置时登记照常受理（手机拿到开发者账号签名前也能先登记），监视器不启动，
//! 启动日志里写明原因。

pub mod apns;
pub mod chats;
pub mod policy;
pub mod store;
pub mod watcher;
mod wording;

use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use cc_panes_core::models::task_binding::{TaskBindingQuery, TaskBindingRole};
use cc_panes_core::services::{
    DeviceTokenService, LaunchHistoryService, SessionIndexService, TaskBindingService,
    TerminalBackend, WorkspaceService,
};
use cc_panes_core::utils::AppPaths;

use self::apns::{ApnsClient, ConfigError, Notification, SendOutcome};
use self::chats::ChatTracker;
use self::policy::{Candidate, CandidateKind, ChatRef, Coalescer, Outgoing, SessionGraph};
use self::store::{PushRegistration, PushStore};
use self::watcher::{PushEvent, TransitionTracker};
use crate::routes::acp::AcpHost;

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

/// 通知文案要用的名字从哪来：会话标题、工作空间。
#[derive(Clone)]
pub struct NameSources {
    pub session_index: Arc<SessionIndexService>,
    pub workspaces: Arc<WorkspaceService>,
}

/// 启动时调用：建登记存储、读 APNs 配置；配置齐全时起监视任务。须在 tokio 运行时内调用。
pub fn init(
    app_paths: Arc<AppPaths>,
    acp_host: Arc<AcpHost>,
    backend: Arc<dyn TerminalBackend>,
    launch_history: Arc<LaunchHistoryService>,
    device_tokens: Arc<DeviceTokenService>,
    task_bindings: Arc<TaskBindingService>,
    names: NameSources,
) {
    let push_dir = app_paths.data_dir().join(PUSH_DIR);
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
            app_paths,
            acp_host,
            backend,
            launch_history,
            device_tokens,
            task_bindings,
            names,
        }));
    }
}

struct Services {
    hub: Arc<PushHub>,
    app_paths: Arc<AppPaths>,
    acp_host: Arc<AcpHost>,
    backend: Arc<dyn TerminalBackend>,
    launch_history: Arc<LaunchHistoryService>,
    device_tokens: Arc<DeviceTokenService>,
    task_bindings: Arc<TaskBindingService>,
    names: NameSources,
}

async fn run_watcher(services: Services) {
    let mut tracker = TransitionTracker::new();
    let mut chat_tracker = ChatTracker::default();
    let mut chat_lists = chats::spawn_poller(services.hub.clone(), services.acp_host.clone());
    let mut coalescer = Coalescer::new();
    let mut interval = tokio::time::interval(POLL_INTERVAL);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        interval.tick().await;
        let poll_backend = services.backend.clone();
        let statuses = tokio::task::spawn_blocking(move || poll_backend.get_all_status()).await;
        let now = Instant::now();
        let now_ms = u64::try_from(chrono::Utc::now().timestamp_millis()).unwrap_or(0);
        // 终端后端这轮没应答：只跳过终端事件，对话事件与攒着的推送照常处理
        let events = match statuses {
            Ok(Ok(statuses)) => tracker.observe(now, now_ms, &statuses),
            Ok(Err(error)) => {
                tracing::debug!(%error, "push watcher: status poll failed");
                Vec::new()
            }
            Err(_) => Vec::new(),
        };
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
        while let Ok((seen_at, rows)) = chat_lists.try_recv() {
            for (row, kind) in chat_tracker.observe(seen_at, &rows) {
                let label = chats::engine_label(&services.app_paths, &row.engine_id);
                let candidate = chats::candidate(row, kind, &label);
                for registration in &registrations {
                    // 旧版 App 会把 chatId 当终端会话打开，不发给它
                    if registration.supports_chat()
                        && policy::wants(
                            registration.watch.as_ref(),
                            &candidate,
                            &SessionGraph::default(),
                        )
                    {
                        coalescer.offer(&registration.device_token, candidate.clone());
                    }
                }
            }
        }
        let still_waiting =
            |candidate: &Candidate| chat_tracker.still_waiting(&candidate.session_id);
        for (device_token, outgoing) in coalescer.drain(now, still_waiting) {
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
    let subject = match &lead.chat {
        Some(chat) => {
            let (names, chat) = (services.names.clone(), chat.clone());
            tokio::task::spawn_blocking(move || chat_subject(&names, &chat)).await
        }
        None => {
            let (names, history, bindings) = (
                services.names.clone(),
                services.launch_history.clone(),
                services.task_bindings.clone(),
            );
            let session_id = lead.session_id.clone();
            tokio::task::spawn_blocking(move || {
                terminal_subject(&names, &history, &bindings, &session_id)
            })
            .await
        }
    }
    .unwrap_or_else(|_| Subject {
        place: wording::place(None, None, None),
        task: None,
    });
    compose(lead, sessions, &subject, instance_id)
}

/// 一条通知说的是哪里的哪件事。
#[derive(Debug, Clone, PartialEq, Eq)]
struct Subject {
    /// 通知标题：工作空间 · 项目。
    place: String,
    /// 任务名；查不到时正文只写状态。
    task: Option<String>,
}

fn chat_subject(names: &NameSources, chat: &ChatRef) -> Subject {
    let workspaces = names.workspaces.list_workspaces().unwrap_or_default();
    Subject {
        place: wording::place(
            wording::workspace_of_cwd(&workspaces, &chat.cwd).as_deref(),
            wording::folder(&chat.cwd),
            Some(&chat.engine_label),
        ),
        task: wording::task([chat.title.as_deref()]),
    }
}

/// 任务名依次取：派给 worker 的任务 → CLI 给会话起的标题 → 最近一句话 → 第一句话。
fn terminal_subject(
    names: &NameSources,
    launch_history: &LaunchHistoryService,
    task_bindings: &TaskBindingService,
    session_id: &str,
) -> Subject {
    let record = launch_history
        .find_by_pty_session_id(session_id)
        .ok()
        .flatten();
    let worker_task = task_bindings
        .find_by_session_id(session_id)
        .ok()
        .flatten()
        .filter(|binding| binding.role != TaskBindingRole::Leader)
        .map(|binding| binding.title);
    let resume_id = record.as_ref().and_then(|r| r.resume_session_id.clone());
    let indexed = resume_id
        .and_then(|id| names.session_index.lookup_sessions(&[id]).ok())
        .and_then(|entries| entries.into_iter().next());
    let workspace = record
        .as_ref()
        .and_then(|r| r.workspace_name.as_deref())
        .filter(|name| !name.trim().is_empty())
        .map(|name| {
            let workspaces = names.workspaces.list_workspaces().unwrap_or_default();
            wording::workspace_label(&workspaces, name)
        });
    Subject {
        place: wording::place(
            workspace.as_deref(),
            record.as_ref().map(|r| r.project_name.as_str()),
            record.as_ref().map(|r| r.cli_tool.as_str()),
        ),
        task: wording::task([
            worker_task.as_deref(),
            indexed.as_ref().map(|entry| entry.title.as_str()),
            record.as_ref().and_then(|r| r.last_prompt.as_deref()),
            indexed.as_ref().map(|entry| entry.first_prompt.as_str()),
        ]),
    }
}

/// 组成通知：`subject` = 最急那条说的事，`sessions` > 1 时是汇总。Agent 对话在负载顶层多带
/// `type: "chat"` / `chatId` / `engineId`（`sessionId` 也是 chatId）。
fn compose(
    lead: &Candidate,
    sessions: usize,
    subject: &Subject,
    computer_instance_id: Option<String>,
) -> Notification {
    let (title, body, category) = candidate_text(lead, subject);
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
        computer_instance_id,
        extra: lead.chat.as_ref().map(|chat| {
            let mut extra = serde_json::Map::new();
            extra.insert("type".into(), "chat".into());
            extra.insert("chatId".into(), lead.session_id.clone().into());
            extra.insert("engineId".into(), chat.engine_id.clone().into());
            extra
        }),
        content_available: false,
    }
}

/// 单条候选的（标题，正文，分类）。worker 冒泡：「编排 · X」「「任务」有 N 个 worker 等你处理」。
fn candidate_text(candidate: &Candidate, subject: &Subject) -> (String, String, &'static str) {
    let task = subject.task.as_deref();
    match &candidate.kind {
        CandidateKind::Own(kind) => (
            subject.place.clone(),
            wording::about(task, &kind.body()),
            kind.category(),
        ),
        CandidateKind::Workers { failed, count } => {
            let has = if task.is_some() { "有 " } else { "" };
            let state = if *failed { "出错了" } else { "等你处理" };
            (
                format!("编排 · {}", subject.place),
                wording::about(task, &format!("{has}{count} 个 worker {state}")),
                if *failed { "exited" } else { "waiting" },
            )
        }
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
mod tests;
