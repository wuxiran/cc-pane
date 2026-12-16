use super::*;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// 起一个只应答一次的本地 HTTP server，返回 (url, join_handle)
async fn one_shot_server(response_body: &'static str) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut buf = [0u8; 4096];
        let _ = stream.read(&mut buf).await;
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            response_body.len(),
            response_body
        );
        let _ = stream.write_all(resp.as_bytes()).await;
    });
    format!("http://{}", addr)
}

#[tokio::test]
async fn send_built_accepts_errcode_zero() {
    let url = one_shot_server(r#"{"errcode":0,"errmsg":"ok"}"#).await;
    // no_proxy()：宿主机可能设有 HTTP_PROXY 环境变量，reqwest 默认会读，
    // 把 127.0.0.1 的 mock 请求路由进真实代理（实测报 502）
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let built = BuiltRequest {
        url,
        body: serde_json::json!({"msgtype":"markdown"}),
        headers: vec![],
    };
    assert!(send_built(&client, &built).await.is_ok());
}

#[tokio::test]
async fn send_built_surfaces_platform_error() {
    // HTTP 200 但业务失败：钉钉/企微把错误放 body 的 errcode 里
    let url = one_shot_server(r#"{"errcode":310000,"errmsg":"sign not match"}"#).await;
    // no_proxy()：宿主机可能设有 HTTP_PROXY 环境变量，reqwest 默认会读，
    // 把 127.0.0.1 的 mock 请求路由进真实代理（实测报 502）
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let built = BuiltRequest {
        url,
        body: serde_json::json!({}),
        headers: vec![],
    };
    let err = send_built(&client, &built).await.unwrap_err();
    assert!(err.contains("310000"), "err was: {err}");
    assert!(err.contains("sign not match"));
}

#[test]
fn proxy_settings_build_client() {
    let mut proxy = crate::models::settings::ProxySettings {
        enabled: true,
        proxy_type: "socks5".into(),
        host: "127.0.0.1".into(),
        port: 1080,
        username: None,
        password: None,
        no_proxy: Some("localhost,127.0.0.1".into()),
    };
    assert!(build_http_client(&proxy).is_ok());
    proxy.proxy_type = "http".into();
    assert!(build_http_client(&proxy).is_ok());
    proxy.enabled = false;
    assert!(build_http_client(&proxy).is_ok());
}
