use super::*;
#[test]
fn readonly_rejects_both_input_and_shared_pty_resize() {
    assert!(parse_command(r#"{"type":"input","data":"x"}"#, true).is_err());
    assert!(parse_command(r#"{"type":"resize","cols":80,"rows":24}"#, true).is_err());
}
#[test]
fn validates_dimensions_without_integer_wraparound_or_arbitrary_small_pane_limits() {
    assert_eq!(
        parse_command(r#"{"type":"resize","cols":18,"rows":4}"#, false).unwrap(),
        ClientCommand::Resize(18, 4)
    );
    for cols in [0, 1, 65536, u64::MAX] {
        assert!(parse_command(
            &serde_json::json!({"type":"resize","cols":cols,"rows":1}).to_string(),
            false
        )
        .is_err());
    }
}

type Client =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

/// 起一个真的终端 WebSocket；返回客户端，和「服务端收尾了」的通知。
async fn connect(name: &str) -> (AppState, Client, tokio::sync::oneshot::Receiver<()>) {
    let state = crate::routes::launch_profiles::launch_profiles_tests::test_state(name).0;
    let (done, closed) = tokio::sync::oneshot::channel();
    let done = std::sync::Arc::new(parking_lot::Mutex::new(Some(done)));
    let served = state.clone();
    let app = axum::Router::new().route(
        "/ws",
        axum::routing::get(move |ws: WebSocketUpgrade| async move {
            let access = Access::new(&served, &HeaderMap::new(), None, RequestOrigin::Local, None);
            ws.on_upgrade(move |socket| async move {
                handle_ws(socket, "session-1".into(), served, access).await;
                let _ = done.lock().take().unwrap().send(());
            })
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let (client, _) = connect_async(format!("ws://{address}/ws")).await.unwrap();
    (state, client, closed)
}

#[tokio::test]
async fn quiet_client_that_answers_pings_stays_connected() {
    let (_state, mut client, mut closed) = connect("ws-alive").await;
    let mut pings = 0;
    // 只管读：pong 由协议栈自动回，和浏览器、手机一样。
    let _ = time::timeout(IDLE_TIMEOUT * 3, async {
        while let Some(Ok(message)) = client.next().await {
            pings += usize::from(message.is_ping());
        }
    })
    .await;
    assert!(pings >= 3, "{pings}");
    assert!(closed.try_recv().is_err(), "server closed a live client");
}

#[tokio::test]
async fn client_that_stops_answering_is_closed() {
    let (_state, client, closed) = connect("ws-dead").await;
    // 连接还开着但没人读，也就不会回 pong：等同于手机断网后的半开连接。
    time::timeout(IDLE_TIMEOUT * 5, closed)
        .await
        .expect("half-open connection was never closed")
        .unwrap();
    drop(client);
}
