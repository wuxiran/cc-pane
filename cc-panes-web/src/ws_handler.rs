use crate::state::{AppState, TerminalOutputMode};
use crate::web_auth::RequestOrigin;
use crate::websocket_access::Access;
use axum::{extract::ConnectInfo, http::HeaderMap};
use axum::{
    extract::{
        ws::{Message, WebSocket},
        Extension, Path, State, WebSocketUpgrade,
    },
    response::IntoResponse,
};
use cc_panes_core::models::{TerminalGeometry, TerminalRecoverySnapshot};
use cc_panes_core::services::terminal_output_cursor::{CursorDelta, OutputCursor};
use futures_util::{SinkExt, StreamExt};
use std::net::SocketAddr;
use tokio::time::{self, Duration};
use tokio_tungstenite::connect_async;
use tracing::{info, warn};

/// 与 `/ws/acp` 相同：定期 ping，让 NAT / 代理不掐空闲连接。浏览器和手机的协议栈会自动回 pong。
#[cfg(not(test))]
const PING_INTERVAL: Duration = Duration::from_secs(30);
/// 这么久什么都没收到（连 pong 都没有）= 对端已经不在了，收掉半开连接。
#[cfg(not(test))]
const IDLE_TIMEOUT: Duration = Duration::from_secs(90);
#[cfg(test)]
const PING_INTERVAL: Duration = Duration::from_millis(100);
#[cfg(test)]
const IDLE_TIMEOUT: Duration = Duration::from_millis(600);

const SEND_FAILED: &str = "send failed";
const ACCESS_REVOKED: &str = "access revoked";

pub async fn ws_upgrade(
    ws: WebSocketUpgrade,
    headers: HeaderMap,
    peer: Option<Extension<ConnectInfo<SocketAddr>>>,
    Path(session_id): Path<String>,
    origin: Option<Extension<RequestOrigin>>,
    device_token: Option<Extension<crate::web_auth::DeviceTokenAuth>>,
    State(state): State<AppState>,
) -> impl IntoResponse {
    let origin = origin.map_or(RequestOrigin::Remote, |Extension(origin)| origin);
    let access = Access::new(
        &state,
        &headers,
        peer.map(|Extension(ConnectInfo(addr))| addr.ip()),
        origin,
        device_token.map(|Extension(auth)| auth.0),
    );
    ws.on_upgrade(move |socket| handle_ws(socket, session_id, state, access))
}

async fn handle_ws(socket: WebSocket, session_id: String, state: AppState, access: Access) {
    let opened = time::Instant::now();
    info!(session_id, "terminal WebSocket opened");
    let (mut tx, mut rx) = socket.split();
    let mut ping = time::interval_at(opened + PING_INTERVAL, PING_INTERVAL);
    ping.set_missed_tick_behavior(time::MissedTickBehavior::Delay);
    let mut output = state.ws_emitter.subscribe(&session_id);
    // Both directions belong to this connection. Dropping the losing future closes its
    // socket half/subscription immediately; no detached send task survives a disconnect.
    let send = async {
        let reason = match state.output_mode {
            TerminalOutputMode::Emitter => loop {
                let message = tokio::select! {
                    message = output.recv() => message,
                    _ = ping.tick() => {
                        if tx.send(Message::Ping(Default::default())).await.is_err() {
                            break SEND_FAILED;
                        }
                        continue;
                    }
                };
                let Some(message) = message else {
                    break "output ended";
                };
                if access.permissions(&state).is_none() {
                    break ACCESS_REVOKED;
                }
                if tx.send(Message::Text(message.into())).await.is_err() {
                    break SEND_FAILED;
                }
            },
            TerminalOutputMode::Polling => {
                // daemon 模式下终端输出不经本进程 emitter，但本进程自己产生的会话级事件
                // （续租丢失 `terminal-claim-lost` → `{"type":"claim-lost"}`）仍走 `output`，
                // 两路都要转发。`output` 关闭后不再轮询它，避免 recv() 立即返回 None 空转。
                let mut local_open = true;
                if let Some(url) = state.terminal_backend.event_stream_url(&session_id) {
                    match connect_async(&url).await {
                        Ok((mut stream, _)) => {
                            let reason = loop {
                                let text = tokio::select! {
                                    _ = ping.tick() => {
                                        if tx.send(Message::Ping(Default::default())).await.is_err() {
                                            break SEND_FAILED;
                                        }
                                        continue;
                                    }
                                    message = stream.next() => match message {
                                        Some(Ok(message)) if !message.is_close() => {
                                            match message.to_text() {
                                                Ok(text) => text.to_owned(),
                                                Err(_) => continue,
                                            }
                                        }
                                        _ => break "daemon stream ended",
                                    },
                                    local = output.recv(), if local_open => match local {
                                        Some(local) => local,
                                        None => {
                                            local_open = false;
                                            continue;
                                        }
                                    },
                                };
                                if access.permissions(&state).is_none() {
                                    break ACCESS_REVOKED;
                                }
                                if tx.send(Message::Text(text.into())).await.is_err() {
                                    break SEND_FAILED;
                                }
                            };
                            let _ = tx.close().await;
                            return reason;
                        }
                        Err(error) => {
                            warn!(session_id, %error, "daemon stream unavailable; using snapshot cursor")
                        }
                    }
                }
                let mut cursor = OutputCursor::default();
                let mut sent_geometry = None;
                let mut interval = time::interval(Duration::from_millis(100));
                loop {
                    tokio::select! {
                        _ = interval.tick() => {}
                        _ = ping.tick() => {
                            if tx.send(Message::Ping(Default::default())).await.is_err() {
                                break SEND_FAILED;
                            }
                            continue;
                        }
                        local = output.recv(), if local_open => {
                            match local {
                                Some(local) => {
                                    if access.permissions(&state).is_none() {
                                        break ACCESS_REVOKED;
                                    }
                                    if tx.send(Message::Text(local.into())).await.is_err() {
                                        break SEND_FAILED;
                                    }
                                }
                                None => local_open = false,
                            }
                            continue;
                        }
                    }
                    let backend = state.terminal_backend.clone();
                    let id = session_id.clone();
                    let snapshot = tokio::task::spawn_blocking(move || {
                        backend.get_session_recovery_snapshot(&id)
                    })
                    .await;
                    let snapshot = match snapshot {
                        Ok(Ok(Some(snapshot))) => snapshot,
                        Ok(Ok(None)) => break "session gone",
                        error => {
                            warn!(session_id, ?error, "terminal snapshot polling failed");
                            break "snapshot failed";
                        }
                    };
                    let message = match cursor.recovery(
                        snapshot.checkpoint_epoch,
                        snapshot.end_seq,
                        &snapshot.delta,
                    ) {
                        CursorDelta::Unchanged => continue,
                        CursorDelta::Resync => serde_json::json!({"type":"desync"}),
                        CursorDelta::Data(data) => {
                            let mut message = serde_json::json!({"type":"output", "data":data, "endSeq":snapshot.end_seq});
                            // 与实时流同口径：网格变了就随这批输出下发（镜像客户端换网格）。
                            let geometry = current_geometry(&snapshot);
                            if geometry.is_some() && geometry != sent_geometry {
                                sent_geometry = geometry;
                                message["geometry"] = serde_json::json!(geometry);
                            }
                            message
                        }
                    };
                    if access.permissions(&state).is_none() {
                        break ACCESS_REVOKED;
                    }
                    if tx
                        .send(Message::Text(message.to_string().into()))
                        .await
                        .is_err()
                    {
                        break SEND_FAILED;
                    }
                }
            }
        };
        let _ = tx.close().await;
        reason
    };
    let receive = async {
        loop {
            // 收到任何东西（含自动回的 pong）都算活着。
            let message = match time::timeout(IDLE_TIMEOUT, rx.next()).await {
                Ok(Some(Ok(message))) => message,
                Ok(Some(Err(_))) => break "connection lost",
                Ok(None) => break "client disconnected",
                Err(_) => break "no heartbeat",
            };
            let Some(read_only) = access.permissions(&state) else {
                break ACCESS_REVOKED;
            };
            let command = match message {
                Message::Text(text) => parse_frame(&text, read_only).and_then(|(command, id)| {
                    if let Some(id) = id {
                        remember_command(&session_id, access.command_scope(), id)?;
                    }
                    Ok(command)
                }),
                Message::Binary(data) if !read_only => String::from_utf8(data.to_vec())
                    .map(ClientCommand::Input)
                    .map_err(anyhow::Error::from),
                Message::Close(_) => break "client closed",
                _ => continue,
            };
            let command = match command {
                Ok(command) => command,
                Err(error) => {
                    warn!(session_id, %error, "terminal client command rejected");
                    continue;
                }
            };
            if matches!(command, ClientCommand::Input(_)) && !access.touch_input(&state) {
                break ACCESS_REVOKED;
            }
            let backend = state.terminal_backend.clone();
            let id = session_id.clone();
            let result = tokio::task::spawn_blocking(move || match command {
                ClientCommand::Input(data) => backend.write(&id, &data),
                ClientCommand::Resize(cols, rows) => backend.resize(&id, cols, rows),
            })
            .await;
            if !matches!(result, Ok(Ok(()))) {
                warn!(session_id, ?result, "terminal client operation failed");
                break "terminal operation failed";
            }
        }
    };
    let reason = tokio::select! {
        _ = access.revoked(&state) => ACCESS_REVOKED,
        reason = send => reason,
        reason = receive => reason,
    };
    drop(output);
    state.ws_emitter.cleanup_session(&session_id);
    info!(
        session_id,
        reason,
        seconds = opened.elapsed().as_secs(),
        "terminal WebSocket closed"
    );
}

/// 快照末尾的 PTY 网格：delta 窗口内最后一次 resize，否则 delta 起点网格。
fn current_geometry(snapshot: &TerminalRecoverySnapshot) -> Option<TerminalGeometry> {
    snapshot
        .delta_resizes
        .last()
        .map(|resize| TerminalGeometry {
            cols: resize.cols,
            rows: resize.rows,
        })
        .or(snapshot.delta_geometry)
}

#[derive(Debug, PartialEq)]
enum ClientCommand {
    Input(String),
    Resize(u16, u16),
}
#[cfg(test)]
fn parse_command(text: &str, read_only: bool) -> anyhow::Result<ClientCommand> {
    parse_frame(text, read_only).map(|(command, _)| command)
}

// Legacy binary and unversioned JSON still work. Once either envelope field is
// present both are mandatory. Claim atomically before dispatch, including reconnects.
fn remember_command(session: &str, client: u64, id: String) -> anyhow::Result<()> {
    use std::collections::{HashSet, VecDeque};
    use std::sync::{LazyLock, Mutex};
    use std::time::Instant;
    type Key = (String, u64, String);
    #[derive(Default)]
    struct Window {
        seen: HashSet<Key>,
        expiry: VecDeque<(Instant, Key)>,
    }
    static WINDOW: LazyLock<Mutex<Window>> = LazyLock::new(Default::default);
    let mut window = WINDOW.lock().unwrap_or_else(|e| e.into_inner());
    let now = Instant::now();
    while window.expiry.front().is_some_and(|(at, _)| *at <= now) {
        if let Some((_, key)) = window.expiry.pop_front() {
            window.seen.remove(&key);
        }
    }
    anyhow::ensure!(
        session.len() <= 256 && window.seen.len() < 65536,
        "command replay window full"
    );
    let key = (session.to_owned(), client, id);
    anyhow::ensure!(window.seen.insert(key.clone()), "duplicate requestId");
    window
        .expiry
        .push_back((now + Duration::from_secs(120), key));
    Ok(())
}

fn parse_frame(text: &str, read_only: bool) -> anyhow::Result<(ClientCommand, Option<String>)> {
    let message: serde_json::Value = serde_json::from_str(text)?;
    let kind = message.get("type").and_then(|v| v.as_str()).unwrap_or("");
    if read_only {
        anyhow::bail!("remote read-only mode: command rejected");
    }
    let id = match (message.get("version"), message.get("requestId")) {
        (None, None) => None,
        (Some(v), Some(id)) if v.as_u64() == Some(1) => {
            let id = id
                .as_str()
                .filter(|s| {
                    !s.is_empty() && s.len() <= 128 && s.bytes().all(|b| b.is_ascii_graphic())
                })
                .ok_or_else(|| anyhow::anyhow!("invalid requestId"))?;
            Some(id.to_owned())
        }
        _ => anyhow::bail!("expected version 1 and requestId"),
    };
    let command = match kind {
        "input" => ClientCommand::Input(
            message
                .get("data")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow::anyhow!("input data must be text"))?
                .to_owned(),
        ),
        "resize" => {
            let dimension = |name: &str, min| {
                message
                    .get(name)
                    .and_then(|v| v.as_u64())
                    .and_then(|v| u16::try_from(v).ok())
                    .filter(|v| *v >= min)
                    .ok_or_else(|| anyhow::anyhow!("invalid {name}"))
            };
            ClientCommand::Resize(dimension("cols", 2)?, dimension("rows", 1)?)
        }
        _ => anyhow::bail!("unknown terminal command"),
    };
    Ok((command, id))
}

#[cfg(test)]
#[path = "ws_handler_tests.rs"]
mod tests;
