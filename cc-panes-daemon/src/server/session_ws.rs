//! 单会话 WebSocket：输出推送与输入。

use super::*;

pub(super) async fn ws_session(
    State(config): State<DaemonConfig>,
    Path(id): Path<String>,
    Query(query): Query<WsQuery>,
    ws: WebSocketUpgrade,
) -> Result<impl IntoResponse, (StatusCode, Json<serde_json::Value>)> {
    let upgrade_config = config.clone();
    let _visibility = config.inner.session_visibility.read().await;
    match query.token.as_deref() {
        Some(token) if token == config.token() => {}
        _ => {
            return Err(json_error(
                StatusCode::UNAUTHORIZED,
                "UNAUTHORIZED",
                "Invalid or missing token",
            ));
        }
    }

    // WS 订阅永远放行（只读镜像是设计允许的）；写权限在入站 input 处按租约裁决。
    let caller = query.instance_id.clone();
    Ok(ws.on_upgrade(move |socket| handle_ws(socket, id, upgrade_config, caller)))
}

async fn handle_ws(
    socket: WebSocket,
    session_id: String,
    config: DaemonConfig,
    caller: Option<String>,
) {
    config.touch_session(&session_id);
    let (mut tx, mut rx) = socket.split();
    let mut output = config
        .ws_emitter()
        .subscribe_with_connection(&session_id, caller.clone());
    let send = async {
        while let Some(message) = output.recv().await {
            if tx.send(Message::Text(message.into())).await.is_err() {
                break;
            }
        }
        let _ = tx.close().await;
    };
    let receive = async {
        while let Some(Ok(message)) = rx.next().await {
            let data = match message {
                Message::Text(text) => serde_json::from_str::<serde_json::Value>(&text)
                    .ok()
                    .and_then(|value| {
                        (value.get("type").and_then(|v| v.as_str()) == Some("input"))
                            .then(|| {
                                value
                                    .get("data")
                                    .and_then(|v| v.as_str())
                                    .map(str::to_owned)
                            })
                            .flatten()
                    }),
                Message::Binary(bytes) => String::from_utf8(bytes.to_vec()).ok(),
                Message::Close(_) => break,
                _ => None,
            };
            let Some(data) = data else {
                continue;
            };
            if !config.may_write_session(&session_id, caller.as_deref()) {
                tracing::warn!(session_id, "rejected input from a non-owner connection");
                continue;
            }
            config.touch_session(&session_id);
            let backend = config.terminal_backend_arc();
            let id = session_id.clone();
            if let Err(error) = terminal_io(move || backend.write(&id, &data)).await {
                tracing::warn!(session_id, %error, "terminal socket input failed");
                break;
            }
        }
    };
    tokio::select! { _ = send => {}, _ = receive => {} }
    drop(output);
    config.ws_emitter().cleanup_session(&session_id);
}
