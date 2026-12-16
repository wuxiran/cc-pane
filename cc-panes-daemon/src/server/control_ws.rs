//! 控制 WebSocket：桌面存在性、兜底事件与定向消息。

use super::*;

/// 客户端存在性控制连接：桌面实例启动后保持一条，daemon 据此统计
/// `desktopClientCount`。同时承载没有 session WS 订阅者时的低频兜底事件。
pub(super) async fn ws_control(
    State(config): State<DaemonConfig>,
    Query(query): Query<ControlWsQuery>,
    ws: WebSocketUpgrade,
) -> Result<impl IntoResponse, (StatusCode, Json<serde_json::Value>)> {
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

    let is_desktop = query.kind.as_deref().unwrap_or("desktop") == "desktop";
    let instance_id = query.instance_id;
    // Reserve the desktop before sending 101. Failed upgrades drop the reservation.
    let desktop = if is_desktop {
        Some(
            config
                .register_desktop_client(instance_id.clone())
                .ok_or_else(stopping)?,
        )
    } else {
        None
    };
    Ok(ws.on_upgrade(move |socket| handle_control_ws(socket, config, desktop, instance_id)))
}

/// control 通道的入站消息（客户端 → daemon）。
///
/// 此前 control 是单向的（入站 Text 直接丢弃），hidden 上报需要这条
/// 上行路。旧 daemon 收到 hidden 上报会静默忽略——所以 app 侧**不能假设上报
/// 生效**，前端 512KB 积压必须继续兜底。
/// 一条已消费身份事件的 ack 键（sessionId + 消费到的 resumeId）。
#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct IdentityAckEntry {
    session_id: String,
    resume_id: String,
}

/// 一个会话的输出投递回执（累计 endSeq，B-5）。
#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct OutputAckEntry {
    session_id: String,
    processed_end_seq: u64,
}

/// 一个共享 MCP server 的运行中 HTTP 端点。
#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SharedMcpUrlEntry {
    pub(super) name: String,
    pub(super) url: String,
}

#[derive(Debug, serde::Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub(super) enum ControlInboundMessage {
    /// 声明该连接当前看不见哪些会话（全量覆盖，不是增量）。
    HiddenSessions { sessions: Vec<String> },
    /// 前端已消化到的累计 endSeq（docs/71 §9.2 B-5）。语义是"解析完**或**被
    /// 任何丢弃路径丢弃"，累计值故重复/乱序/丢失都能自愈。旧 app 不发本消息——
    /// daemon 侧 `ever_acked` 保持 false，闸门据此降级放行，行为等同回执机制之前。
    OutputAck { sessions: Vec<OutputAckEntry> },
    /// 桌面端确认已消费这些身份事件（outbox ack，docs/86 3.1）。留存条目
    /// 据此移除，app 重启后不再全量重放历史事件。旧 app 不发本消息——
    /// 留存照旧累积，行为等同 ack 机制之前。
    IdentityAck { events: Vec<IdentityAckEntry> },
    /// 共享 MCP running URL 全量表（全量覆盖）。server 子进程归 app 所有，
    /// daemon 侧 running map 恒空，只能靠推送拿到真值。
    SharedMcpUrls { servers: Vec<SharedMcpUrlEntry> },
    #[serde(other)]
    Unknown,
}

/// hidden 按连接记账。**优先用客户端自报的 instanceId**——它与该实例全部
/// per-session WS 的 instanceId 同源，闸门靠这个同源性把「control 上报的
/// hidden 集合」关联到「会话订阅」。旧客户端缺失时退回进程内计数（此时
/// 上报无法关联到任何订阅，闸门对其不生效——设计内的降级）。
fn control_connection_id(instance_id: Option<String>) -> String {
    static CONTROL_CONNECTION_SEQ: std::sync::atomic::AtomicU64 =
        std::sync::atomic::AtomicU64::new(0);
    instance_id.unwrap_or_else(|| {
        format!(
            "ctl-{}",
            CONTROL_CONNECTION_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        )
    })
}

/// 处理一条既有 control 入站消息（协议 v1 之外的那部分）。
fn dispatch_control_message(
    config: &DaemonConfig,
    is_desktop: bool,
    connection_id: &str,
    text: &str,
) {
    match serde_json::from_str::<ControlInboundMessage>(text) {
        Ok(ControlInboundMessage::HiddenSessions { sessions }) => {
            config
                .ws_emitter()
                .set_hidden_sessions(connection_id, &sessions);
        }
        Ok(ControlInboundMessage::IdentityAck { events }) => {
            let keys: Vec<(String, String)> = events
                .into_iter()
                .map(|entry| (entry.session_id, entry.resume_id))
                .collect();
            config.ws_emitter().ack_identity_events(&keys);
        }
        Ok(ControlInboundMessage::OutputAck { sessions }) => {
            for entry in sessions {
                config
                    .terminal_backend()
                    .ack_terminal_output(&entry.session_id, entry.processed_end_seq);
            }
        }
        Ok(ControlInboundMessage::SharedMcpUrls { servers }) => {
            if is_desktop && !crate::shared_mcp_owner::active(config) {
                let urls = servers
                    .into_iter()
                    .map(|entry| (entry.name, entry.url))
                    .collect::<HashMap<_, _>>();
                config
                    .terminal_backend()
                    .set_shared_mcp_url_override(Some(urls));
            }
        }
        // 未知消息静默忽略：新版 app 对旧 daemon 发新消息时
        // 不应把连接搞崩。
        Ok(ControlInboundMessage::Unknown) | Err(_) => {}
    }
}

async fn handle_control_ws(
    socket: WebSocket,
    config: DaemonConfig,
    desktop: Option<DesktopClientGuard>,
    instance_id: Option<String>,
) {
    let is_desktop = desktop.is_some();
    let connection_id = control_connection_id(instance_id);
    if is_desktop {
        info!(
            desktop_client_count = config.desktop_client_count(),
            "desktop control client connected"
        );
    }

    let mut control_rx = config.ws_emitter().subscribe_control();
    // 定向可靠队列（docs/123 §4.2）：uiCall / welcome / uiCancel 只发给这条连接，
    // 满了由入队方以 DESKTOP_BUSY 报错，不经可丢的广播通道。
    let orchestrator = config.orchestrator().clone();
    let conn_id = orchestrator.providers().next_connection_id();
    let (queue, mut directed_rx) = DirectedQueue::channel(conn_id, DIRECTED_QUEUE_CAPACITY);
    let protocol_conn = ControlConnection {
        conn_id,
        is_desktop,
        queue,
    };
    orchestrator.connection_opened(&protocol_conn);
    let (mut ws_tx, mut ws_rx) = socket.split();
    loop {
        tokio::select! {
            message = control_rx.recv() => {
                let Some(message) = message else { break };
                if ws_tx.send(Message::Text(message.into())).await.is_err() {
                    break;
                }
            }
            message = directed_rx.next(orchestrator.providers()) => {
                // 本连接自己持有发送端，接收端不会先于循环关闭。已撤销 / 已过期的
                // uiCall 在 next() 里被压下，不会写上线。
                let Some(message) = message else { break };
                let frame = axum::extract::ws::Utf8Bytes::from(message);
                if ws_tx.send(Message::Text(frame.clone())).await.is_err() {
                    break;
                }
                orchestrator.notices.written(
                    protocol_conn.conn_id, frame.as_str(), orchestrator.providers(),
                );
            }
            message = ws_rx.next() => {
                let Some(Ok(message)) = message else { break };
                match message {
                    Message::Ping(payload) => {
                        if ws_tx.send(Message::Pong(payload)).await.is_err() {
                            break;
                        }
                    }
                    Message::Close(_) => break,
                    Message::Text(text) => {
                        // 先试协议 v1（hello / uiResult / uiBusy / launchAck）；
                        // 不是它的消息原样落到下面的既有解析器。
                        match orchestrator.handle_text(&protocol_conn, &text) {
                            UplinkOutcome::Handled => continue,
                            UplinkOutcome::Close => break,
                            UplinkOutcome::NotMine => {}
                        }
                        dispatch_control_message(&config, is_desktop, &connection_id, &text);
                    }
                    _ => {}
                }
            }
        }
    }
    // 在途 uiCall 以 DESKTOP_DISCONNECTED 结束，primary 顺延（docs/123 §4.3）。
    orchestrator.connection_closed(&protocol_conn);

    // 连接结束：清掉它的 hidden 标记，否则重连后的新订阅会被旧标记压住，
    // 表现为「重连后永久收不到输出」且零报错。
    config.ws_emitter().clear_connection_hidden(&connection_id);

    if is_desktop {
        config.terminal_backend().set_shared_mcp_url_override(None);
        info!("shared MCP URL cache cleared; new sessions will not inject shared MCP");
    }

    if is_desktop {
        // guard 在函数返回时 drop，这里先打日志（-1 生效前的计数减一即最终值）
        info!(
            desktop_client_count = config.desktop_client_count().saturating_sub(1),
            "desktop control client disconnected"
        );
    }
}
