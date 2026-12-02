//! 手机推送（iOS APNs）：登记 + 服务端会话状态监视 + 发送。
//!
//! - `store`：`<data_dir>/push/registrations.json`，登记绑在已配对设备令牌上；
//! - `watcher`：拉 `get_all_status()` 快照比对相位，产出「做完 / 等输入 / 退出」事件；
//! - `apns`：HTTP/2 + ES256 JWT 发送器，配置见 `apns.rs` 模块文档。
//!
//! 没有 APNs 配置时登记照常受理（手机拿到开发者账号签名前也能先登记），监视器不启动，
//! 启动日志里写明原因。

pub mod apns;
pub mod store;
pub mod watcher;

use std::path::Path;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use cc_panes_core::services::{DeviceTokenService, LaunchHistoryService, TerminalBackend};

use self::apns::{ApnsClient, ConfigError, Notification, SendOutcome};
use self::store::PushStore;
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
        tokio::spawn(run_watcher(hub, backend, launch_history, device_tokens));
    }
}

async fn run_watcher(
    hub: Arc<PushHub>,
    backend: Arc<dyn TerminalBackend>,
    launch_history: Arc<LaunchHistoryService>,
    device_tokens: Arc<DeviceTokenService>,
) {
    let mut tracker = TransitionTracker::new();
    let mut interval = tokio::time::interval(POLL_INTERVAL);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        interval.tick().await;
        let poll_backend = backend.clone();
        let statuses =
            match tokio::task::spawn_blocking(move || poll_backend.get_all_status()).await {
                Ok(Ok(statuses)) => statuses,
                Ok(Err(error)) => {
                    tracing::debug!(%error, "push watcher: status poll failed");
                    continue;
                }
                Err(_) => continue,
            };
        let events = tracker.observe(Instant::now(), &statuses);
        if events.is_empty() || hub.store.list().is_empty() {
            continue;
        }
        for event in events {
            let notification = describe_event(&event, &launch_history, device_tokens.instance_id());
            deliver(&hub, &device_tokens, &notification).await;
        }
    }
}

/// 标题：项目名 · CLI（启动记录里查），查不到用通用名。
fn describe_event(
    event: &PushEvent,
    launch_history: &LaunchHistoryService,
    instance_id: Option<String>,
) -> Notification {
    let record = launch_history
        .find_by_pty_session_id(&event.session_id)
        .ok()
        .flatten();
    let title = notification_title(
        record.as_ref().map(|r| r.project_name.as_str()),
        record.as_ref().map(|r| r.cli_tool.as_str()),
    );
    Notification {
        title,
        body: event.kind.body(),
        session_id: event.session_id.clone(),
        category: event.kind.category().to_string(),
        computer_instance_id: instance_id,
    }
}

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

async fn deliver(hub: &PushHub, device_tokens: &DeviceTokenService, notification: &Notification) {
    let Some(apns) = hub.apns.as_ref() else {
        return;
    };
    // 设备令牌被吊销的登记不再推（登记里存的是令牌记录 id）
    let paired: std::collections::HashSet<String> =
        device_tokens.list().into_iter().map(|r| r.id).collect();
    for registration in hub.store.list() {
        if !paired.contains(&registration.device_id) {
            continue;
        }
        // 配置里写了 bundleId 时只推这个 App（APNs 密钥属于这个 App 的团队）
        if apns
            .default_bundle_id
            .as_deref()
            .is_some_and(|bundle| bundle != registration.bundle_id)
        {
            continue;
        }
        let topic = registration.bundle_id.as_str();
        match apns
            .send(
                registration.environment,
                &registration.device_token,
                topic,
                notification,
            )
            .await
        {
            SendOutcome::Delivered => {}
            SendOutcome::TokenInvalid => {
                tracing::info!(
                    token = %store::token_hint(&registration.device_token),
                    "APNs token no longer valid; removing registration"
                );
                let _ = hub.store.remove_token(&registration.device_token);
            }
            SendOutcome::Failed(error) => {
                tracing::warn!(%error, "APNs send failed");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::notification_title;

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
