//! Bind existing Tauri commands to an explicitly advertised ACP owner.
//! Switching to another start path after sending a request could run it twice.
use std::{collections::HashMap, path::Path, sync::Arc, time::Duration};

use cc_panes_api::acp_bridge_routes::DesktopAction;
use cc_panes_core::{
    events::EventEmitter,
    services::{acp_chat_service::ACP_CHAT_EVENT, AcpChatService, AcpChatSnapshot},
    utils::{orchestrator_manifest, AppError, AppPaths, AppResult},
};
use futures_util::StreamExt;
use serde_json::{json, Value};
use tauri::{AppHandle, Manager};
use tokio::sync::oneshot;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

/// Host mode captured once when this desktop process started. Changing
/// `orchestrator.host` requires a restart, so ACP chat routing must not
/// follow the live setting: flipping `auto` -> `desktop` mid-run would stop
/// routing to chats the daemon still owns and let the desktop create a
/// second chat with the same id.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct StartupHostMode {
    desktop_is_host: bool,
}

impl StartupHostMode {
    pub(crate) fn capture(
        orchestrator: &cc_panes_core::models::orchestrator_settings::OrchestratorSettings,
    ) -> Self {
        Self {
            desktop_is_host: orchestrator.desktop_is_host(),
        }
    }

    pub(crate) fn desktop_is_host(self) -> bool {
        self.desktop_is_host
    }
}

fn startup_desktop_is_host(app: &AppHandle) -> bool {
    desktop_is_host_for_routing(app.try_state::<StartupHostMode>().map(|mode| *mode))
}

fn desktop_is_host_for_routing(mode: Option<StartupHostMode>) -> bool {
    // Not captured (never expected): fail safe to local-only routing.
    mode.is_none_or(StartupHostMode::desktop_is_host)
}

#[derive(Default)]
pub(crate) struct AcpSubscriptions(parking_lot::Mutex<HashMap<String, oneshot::Sender<()>>>);

pub(crate) struct Client {
    port: u16,
    token: String,
}

fn endpoint(data_dir: &Path) -> Option<Client> {
    let text =
        std::fs::read_to_string(data_dir.join(orchestrator_manifest::ORCHESTRATOR_MANIFEST_FILE))
            .ok()?;
    let json: Value = serde_json::from_str(&text).ok()?;
    if json["daemonAcp"] != true || json["lifecycle"] == "stopped" {
        return None;
    }
    // Old manifests can fall back to a session token. Desktop requests never do.
    let token = json.pointer("/bridge/token")?.as_str()?.to_owned();
    let (port, session) = orchestrator_manifest::parse_endpoint(&text)?;
    (!token.is_empty() && token != session).then_some(Client { port, token })
}

pub(crate) async fn for_chat(
    app: &AppHandle,
    service: &AcpChatService,
    chat: &str,
) -> Option<Client> {
    if startup_desktop_is_host(app) || service.snapshot(chat).await.is_some() {
        return None;
    }
    endpoint(app.state::<Arc<AppPaths>>().data_dir())
}

pub(super) fn detach(app: &AppHandle, id: &str) {
    app.state::<AcpSubscriptions>().0.lock().remove(id);
}

impl Client {
    pub(crate) async fn send(&self, id: &str, action: DesktopAction) -> AppResult<Value> {
        let path = format!(
            "http://127.0.0.1:{}/acp/desktop/{}",
            self.port,
            urlencoding::encode(id)
        );
        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(3))
            .timeout(Duration::from_secs(240))
            .build()
            .map_err(|e| AppError::from(e.to_string()))?;
        let reply = client
            .post(path)
            .bearer_auth(&self.token)
            .json(&action)
            .send()
            .await
            .map_err(|e| AppError::coded("ACP_HOST_UNAVAILABLE", e.to_string()))?;
        let status = reply.status();
        let body = reply.json::<Value>().await.map_err(|_| {
            AppError::coded(
                "ACP_HOST_UNAVAILABLE",
                format!("Invalid response from chat host ({status})"),
            )
        })?;
        if !status.is_success() {
            return Err(AppError::coded(
                body["code"].as_str().unwrap_or("ACP_ERROR"),
                body["message"]
                    .as_str()
                    .unwrap_or("ACP host refused the request"),
            ));
        }
        Ok(body)
    }

    pub(super) async fn attach(
        &self,
        app: &AppHandle,
        id: &str,
        action: DesktopAction,
    ) -> AppResult<Option<AcpChatSnapshot>> {
        let starting = matches!(action, DesktopAction::Start { .. });
        let body = self.send(id, action).await?;
        if body.is_null() {
            detach(app, id);
            return Ok(None);
        }
        let snapshot: AcpChatSnapshot = serde_json::from_value(body["snapshot"].clone())
            .map_err(|e| AppError::from(e.to_string()))?;
        if snapshot.chat_id != id {
            return Err(AppError::from("Chat host returned a different chat id"));
        }
        let state = app.state::<AcpSubscriptions>();
        let mut streams = state.0.lock();
        streams.retain(|_, stop| !stop.is_closed());
        if starting || !streams.contains_key(id) {
            let after = body["replayAfter"].as_u64().unwrap_or(0);
            let (stop, cancelled) = oneshot::channel();
            streams.insert(id.to_owned(), stop);
            let app = app.clone();
            let id = id.to_owned();
            tauri::async_runtime::spawn(async move {
                tokio::select! {
                    _ = cancelled => {}
                    _ = watch(&app, &id, after) => {}
                }
            });
        }
        Ok(Some(snapshot))
    }
}

/// Replay from zero once, then keep the last delivered sequence across socket
/// reconnects. A snapshot on reset precedes the retained event suffix.
async fn watch(app: &AppHandle, id: &str, mut seq: u64) {
    let emitter = crate::emitter::TauriEmitter::new(app.clone());
    let paths = app.state::<Arc<AppPaths>>();
    let mut synced = false;
    let mut missing = None;
    let mut delay = Duration::from_millis(200);
    loop {
        let Some(client) = endpoint(paths.data_dir()) else {
            // Retirement and the next manifest publication are separate.
            // Preserve the cursor across a handover instead of dropping events.
            if missing
                .get_or_insert_with(tokio::time::Instant::now)
                .elapsed()
                >= Duration::from_secs(120)
            {
                return;
            }
            tokio::time::sleep(delay).await;
            delay = (delay * 2).min(Duration::from_secs(5));
            continue;
        };
        missing = None;
        let url = format!(
            "ws://127.0.0.1:{}/acp/ws/{}?afterSeq={seq}",
            client.port,
            urlencoding::encode(id)
        );
        let Ok(mut request) = url.into_client_request() else {
            return;
        };
        let Ok(mut bearer) = format!("Bearer {}", client.token).parse::<axum::http::HeaderValue>()
        else {
            return;
        };
        bearer.set_sensitive(true);
        request.headers_mut().insert("authorization", bearer);
        match tokio::time::timeout(
            Duration::from_secs(4),
            tokio_tungstenite::connect_async(request),
        )
        .await
        {
            Ok(Ok((mut socket, _))) => {
                delay = Duration::from_millis(200);
                while let Some(Ok(frame)) = socket.next().await {
                    let Ok(raw) = frame.to_text() else { continue };
                    let Ok(value) = serde_json::from_str::<Value>(raw) else {
                        continue;
                    };
                    if value["type"] == "synchronized" {
                        synced = true;
                    }
                    if let Some(event) = project(id, &mut seq, &value) {
                        let terminal = event["kind"] == "state"
                            && matches!(
                                event["payload"]["phase"].as_str(),
                                Some("exited" | "failed")
                            );
                        let _ = emitter.emit(ACP_CHAT_EVENT, event);
                        if terminal && synced {
                            return;
                        }
                    }
                }
            }
            Ok(Err(tokio_tungstenite::tungstenite::Error::Http(response)))
                if response.status() == 404 =>
            {
                return
            }
            _ => {}
        }
        tokio::time::sleep(delay).await;
        delay = (delay * 2).min(Duration::from_secs(5));
    }
}

fn project(id: &str, seq: &mut u64, frame: &Value) -> Option<Value> {
    match frame["type"].as_str()? {
        "event" => {
            let next = frame["seq"].as_u64()?;
            if next <= *seq {
                return None;
            }
            *seq = next;
            Some(json!({"chatId":id,"kind":frame["kind"],"payload":frame["payload"]}))
        }
        "reset" => {
            *seq = frame["floorSeq"].as_u64()?.saturating_sub(1);
            (!frame["snapshot"].is_null())
                .then(|| json!({"chatId":id,"kind":"state","payload":frame["snapshot"]}))
        }
        "synchronized" => {
            *seq = frame["lastSeq"].as_u64()?;
            None
        }
        _ => None,
    }
}

pub(crate) async fn active_in(app: &AppHandle, cwd: &str) -> AppResult<bool> {
    if startup_desktop_is_host(app) {
        return Ok(false);
    }
    let Some(client) = endpoint(app.state::<Arc<AppPaths>>().data_dir()) else {
        return Ok(false);
    };
    client
        .send("checkpoint", DesktopAction::ActiveIn { cwd: cwd.into() })
        .await?
        .as_bool()
        .ok_or_else(|| AppError::from("Unable to verify the daemon chat state"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn acp_routing_keeps_the_startup_host_mode_until_restart() {
        if std::env::var_os("CC_PANES_ORCHESTRATOR_HOST").is_some() {
            return; // The env override pins both sides; nothing to compare.
        }
        let dir = tempfile::tempdir().unwrap();
        let settings = cc_panes_core::services::SettingsService::new_with_config_path(
            dir.path().join("config.toml"),
        );
        let auto = serde_json::from_str(r#"{"host":"auto"}"#).unwrap();
        settings
            .update_desktop_settings(settings.get_settings(), auto, |_| Ok(()))
            .unwrap();
        let mode = StartupHostMode::capture(&settings.get_settings().orchestrator);
        assert!(!desktop_is_host_for_routing(Some(mode)));
        // The user switches back to desktop; the UI says a restart is required.
        let desktop = serde_json::from_str(r#"{"host":"desktop"}"#).unwrap();
        settings
            .update_desktop_settings(settings.get_settings(), desktop, |_| Ok(()))
            .unwrap();
        assert!(settings.get_settings().orchestrator.desktop_is_host());
        // Chats the daemon owns must stay routed to it until restart.
        assert!(!desktop_is_host_for_routing(Some(mode)));
        assert!(desktop_is_host_for_routing(None));
        // Every routing decision in this module must use the captured mode.
        let source = include_str!("daemon.rs");
        let body = &source[..source.find("#[cfg(test)]").unwrap()];
        assert!(!body.contains(".get_settings()"));
    }
    #[test]
    fn acp_remote_replay_filters_duplicates_and_handles_a_reset() {
        let mut seq = 4;
        let event = json!({"type":"event","seq":5,"kind":"update","payload":{"newKind":true}});
        assert_eq!(
            project("tab", &mut seq, &event).unwrap(),
            json!({"chatId":"tab","kind":"update","payload":{"newKind":true}})
        );
        assert!(project("tab", &mut seq, &event).is_none());
        assert!(project(
            "tab",
            &mut seq,
            &json!({"type":"reset","floorSeq":2,"snapshot":{"phase":"ready"}})
        )
        .is_some());
        assert_eq!(seq, 1);
        assert!(project("tab", &mut seq, &event).is_some());
    }
}
