//! `POST /api/acp/handoff`：任意引擎互换 / 预览 / 摘要留给下一条消息 / 立即发送 / 错误码 / 远程只读。
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex};

use axum::{
    body::Body,
    extract::{connect_info::ConnectInfo, Path as UrlPath},
    http::{header, HeaderMap, Request, StatusCode},
    response::IntoResponse,
    routing::{get, post},
    Json, Router,
};
use serde_json::{json, Value};
use tower::util::ServiceExt;

use super::{remote_settings, test_dir, test_state};
use crate::routes::acp::AcpHost;

const TOKEN: &str = "bridge-token";

#[derive(Clone)]
struct Upstream {
    seen: Arc<Mutex<Vec<String>>>,
    prompts: Arc<Mutex<Vec<Value>>>,
    target_available: bool,
    /// 前 N 次 prompt 回 409（新会话还没就绪）。
    prompt_conflicts: Arc<Mutex<usize>>,
}

impl Upstream {
    fn new(target_available: bool, prompt_conflicts: usize) -> Self {
        Self {
            seen: Arc::default(),
            prompts: Arc::default(),
            target_available,
            prompt_conflicts: Arc::new(Mutex::new(prompt_conflicts)),
        }
    }

    fn seen(&self) -> Vec<String> {
        self.seen.lock().unwrap().clone()
    }

    fn log(&self, line: String) {
        self.seen.lock().unwrap().push(line);
    }
}

fn authorized(headers: &HeaderMap) -> bool {
    headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        == Some("Bearer bridge-token")
}

async fn spawn_upstream(upstream: Upstream) -> String {
    let (list, create, detail, engines, prompt) = (
        upstream.clone(),
        upstream.clone(),
        upstream.clone(),
        upstream.clone(),
        upstream.clone(),
    );
    let app = Router::new()
        .route(
            "/acp/chats",
            get(move |headers: HeaderMap| {
                let up = list.clone();
                async move {
                    assert!(authorized(&headers));
                    up.log("GET /acp/chats".into());
                    Json(json!([
                        {"chatId": "mobile-claude", "engineId": "claude", "cwd": "/repo", "status": "ready"},
                        {"chatId": "mobile-codex", "engineId": "codex-app-server", "cwd": "/repo", "status": "ready"},
                    ]))
                }
            })
            .post(move |headers: HeaderMap, Json(body): Json<Value>| {
                let up = create.clone();
                async move {
                    assert!(authorized(&headers));
                    up.log(format!("POST /acp/chats {body}"));
                    Json(json!({"snapshot": {"chatId": "mobile-new", "engineId": body["engineId"],
                        "phase": "ready", "models": {"currentModelId": "sonnet",
                        "availableModels": [{"modelId": "sonnet", "name": "Sonnet"}]}}, "lastSeq": 2}))
                }
            }),
        )
        .route(
            "/acp/chats/{id}",
            get(move |UrlPath(id): UrlPath<String>| {
                let up = detail.clone();
                async move {
                    up.log(format!("GET /acp/chats/{id}"));
                    Json(json!({"snapshot": {"chatId": id, "engineId": "claude",
                        "models": {"currentModelId": "opus", "availableModels": [{"modelId": "opus", "name": "Opus"}]}},
                        "lastSeq": 9}))
                }
            }),
        )
        .route(
            "/acp/engines",
            get(move || {
                let up = engines.clone();
                async move {
                    up.log("GET /acp/engines".into());
                    Json(json!([
                        {"id": "codex-app-server", "label": "Codex", "available": up.target_available},
                        {"id": "claude", "label": "Claude Code", "available": true},
                    ]))
                }
            }),
        )
        .route(
            "/acp/chats/{id}/prompt",
            post(
                move |headers: HeaderMap, UrlPath(id): UrlPath<String>, Json(body): Json<Value>| {
                    let up = prompt.clone();
                    async move {
                        let origin = headers
                            .get("x-ccpanes-origin")
                            .and_then(|value| value.to_str().ok())
                            .unwrap_or("-")
                            .to_string();
                        up.log(format!("POST prompt {id} [{origin}]"));
                        {
                            let mut conflicts = up.prompt_conflicts.lock().unwrap();
                            if *conflicts > 0 {
                                *conflicts -= 1;
                                return (
                                    StatusCode::CONFLICT,
                                    Json(json!({"code": "ACP_SESSION_NOT_READY", "message": "not ready"})),
                                )
                                    .into_response();
                            }
                        }
                        up.prompts.lock().unwrap().push(body.clone());
                        Json(json!({"promptId": body["promptId"]})).into_response()
                    }
                },
            ),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    format!("http://{addr}")
}

fn app_for(name: &str, base: String) -> Router {
    let mut state = test_state(name);
    state.acp_host = Arc::new(AcpHost::fixed(base, TOKEN));
    super::super::build_router(state)
}

fn local_post(body: Value) -> Request<Body> {
    let mut request = Request::post("/api/acp/handoff")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    request.extensions_mut().insert(ConnectInfo(SocketAddr::new(
        IpAddr::from([127, 0, 0, 1]),
        4545,
    )));
    request
}

async fn body_json(response: axum::response::Response) -> Value {
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .unwrap();
    serde_json::from_slice(&bytes).unwrap()
}

fn transcript() -> Value {
    json!([
        {"type": "user", "text": "修一下登录页的 bug"},
        {"type": "assistant", "text": "我先看看 login.tsx"},
        {"type": "tool_call", "call": {"status": "completed", "kind": "edit",
            "content": [{"type": "diff", "path": "/repo/login.tsx", "oldText": "a", "newText": "b"}]}},
        {"type": "assistant", "text": "已修复空密码校验"},
    ])
}

#[tokio::test]
async fn dry_run_previews_without_creating_a_chat() {
    let upstream = Upstream::new(true, 0);
    let app = app_for("handoff-dry", spawn_upstream(upstream.clone()).await);
    let response = app
        .oneshot(local_post(json!({
            "sourceChatId": "mobile-claude", "targetEngineId": "codex-app-server",
            "items": transcript(), "dryRun": true
        })))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = body_json(response).await;
    assert_eq!(body["dryRun"], true);
    assert_eq!(body["targetEngineId"], "codex-app-server");
    assert_eq!(body["cwd"], "/repo");
    assert_eq!(body["fromLabel"], "Claude Code · Opus");
    assert_eq!(body["toLabel"], "Codex");
    assert_eq!(body["preview"]["userMessages"], 1);
    assert_eq!(body["preview"]["assistantMessages"], 1);
    assert_eq!(body["preview"]["files"], json!(["/repo/login.tsx"]));
    let context = body["context"].as_str().unwrap();
    assert!(context.starts_with("<handoff_context>"));
    assert!(context.contains("修一下登录页的 bug"));
    assert!(body.get("chat").is_none());
    assert!(!upstream.seen().iter().any(|line| line.starts_with("POST")));
}

#[tokio::test]
async fn switch_creates_target_chat_and_returns_context_for_next_message() {
    let upstream = Upstream::new(true, 0);
    let app = app_for("handoff-switch", spawn_upstream(upstream.clone()).await);
    // 任意方向：Codex → Claude
    let response = app
        .oneshot(local_post(json!({
            "sourceChatId": "mobile-codex", "targetEngineId": "claude", "items": transcript()
        })))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = body_json(response).await;
    assert_eq!(body["chat"]["snapshot"]["chatId"], "mobile-new");
    assert_eq!(body["chat"]["snapshot"]["engineId"], "claude");
    assert_eq!(body["promptSent"], false);
    assert!(body.get("promptId").is_none());
    // 目标侧标签带上新会话的模型
    assert_eq!(body["toLabel"], "Claude Code · Sonnet");
    let context = body["context"].as_str().unwrap();
    assert!(context.contains("handled by Codex · Opus"), "{context}");
    assert!(
        context.contains("handed off to you (Claude Code · Sonnet)"),
        "{context}"
    );
    let seen = upstream.seen();
    assert!(
        seen.iter().any(|line| line.starts_with("POST /acp/chats {")
            && line.contains("\"cwd\":\"/repo\"")
            && line.contains("\"engineId\":\"claude\"")),
        "{seen:?}"
    );
    // 桌面语义：摘要挂到用户下一条消息前，换引擎时不发任何消息
    assert!(!seen.iter().any(|line| line.starts_with("POST prompt")));
}

#[tokio::test]
async fn empty_transcript_still_switches_without_context() {
    let upstream = Upstream::new(true, 0);
    let app = app_for("handoff-empty", spawn_upstream(upstream.clone()).await);
    let response = app
        .oneshot(local_post(json!({
            "sourceChatId": "mobile-claude", "targetEngineId": "codex-app-server",
            "items": [{"type": "notice", "text": "x"}]
        })))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = body_json(response).await;
    assert_eq!(body["chat"]["snapshot"]["chatId"], "mobile-new");
    assert!(body["context"].is_null());
    assert!(body["preview"].is_null());
}

#[tokio::test]
async fn explicit_prompt_is_sent_immediately_after_context() {
    let upstream = Upstream::new(true, 1);
    let app = app_for("handoff-run", spawn_upstream(upstream.clone()).await);
    let response = app
        .oneshot(local_post(json!({
            "sourceChatId": "mobile-claude", "targetEngineId": "codex-app-server",
            "items": transcript(), "prompt": "继续把测试补上"
        })))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = body_json(response).await;
    assert_eq!(body["promptSent"], true);
    assert!(body["promptError"].is_null(), "{body}");
    // 第一次 409（未就绪）后重试成功；来源头是本机 → mobile。
    let seen = upstream.seen();
    assert_eq!(
        seen.iter()
            .filter(|line| line.starts_with("POST prompt mobile-new [mobile]"))
            .count(),
        2
    );
    let prompts = upstream.prompts.lock().unwrap().clone();
    assert_eq!(prompts.len(), 1);
    let blocks = prompts[0]["blocks"].as_array().unwrap();
    assert!(blocks[0]["text"]
        .as_str()
        .unwrap()
        .starts_with("<handoff_context>"));
    assert_eq!(blocks[1]["text"], "继续把测试补上");
    assert_eq!(prompts[0]["promptId"], body["promptId"]);
}

#[tokio::test]
async fn prompt_failure_is_reported_but_chat_is_returned() {
    let upstream = Upstream::new(true, 5);
    let app = app_for(
        "handoff-prompt-fail",
        spawn_upstream(upstream.clone()).await,
    );
    let response = app
        .oneshot(local_post(json!({
            "sourceChatId": "mobile-claude", "targetEngineId": "codex-app-server",
            "items": transcript(), "prompt": "go"
        })))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = body_json(response).await;
    assert_eq!(body["chat"]["snapshot"]["chatId"], "mobile-new");
    assert_eq!(body["promptSent"], false);
    assert_eq!(body["promptError"], "not ready");
}

#[tokio::test]
async fn rejects_bad_sources_and_targets() {
    let upstream = Upstream::new(true, 0);
    let base = spawn_upstream(upstream.clone()).await;
    let cases = [
        (
            json!({"sourceChatId": "missing", "targetEngineId": "claude", "items": transcript()}),
            StatusCode::CONFLICT,
            "HANDOFF_SOURCE_NOT_FOUND",
        ),
        (
            json!({"sourceChatId": "mobile-claude", "targetEngineId": "claude", "items": transcript()}),
            StatusCode::BAD_REQUEST,
            "HANDOFF_SAME_ENGINE",
        ),
        (
            json!({"sourceChatId": "mobile-claude", "targetEngineId": "grok", "items": transcript()}),
            StatusCode::CONFLICT,
            "HANDOFF_ENGINE_UNAVAILABLE",
        ),
        (
            json!({"sourceChatId": "mobile-claude", "items": transcript()}),
            StatusCode::BAD_REQUEST,
            "HANDOFF_BAD_REQUEST",
        ),
        (
            json!({"sourceChatId": "../mcp", "targetEngineId": "claude", "items": transcript()}),
            StatusCode::BAD_REQUEST,
            "HANDOFF_BAD_REQUEST",
        ),
        (
            json!({"items": transcript()}),
            StatusCode::UNPROCESSABLE_ENTITY,
            "HANDOFF_BAD_REQUEST",
        ),
    ];
    for (index, (request, status, code)) in cases.into_iter().enumerate() {
        let app = app_for(&format!("handoff-bad-{index}"), base.clone());
        let response = app.oneshot(local_post(request)).await.unwrap();
        assert_eq!(response.status(), status, "{code}");
        assert_eq!(body_json(response).await["code"], code);
    }
    assert!(!upstream.seen().iter().any(|line| line.starts_with("POST")));

    let unavailable = Upstream::new(false, 0);
    let app = app_for("handoff-unavailable", spawn_upstream(unavailable).await);
    let response = app
        .oneshot(local_post(json!({
            "sourceChatId": "mobile-claude", "targetEngineId": "codex-app-server", "items": transcript()
        })))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CONFLICT);
    assert_eq!(
        body_json(response).await["code"],
        "HANDOFF_ENGINE_UNAVAILABLE"
    );
}

#[tokio::test]
async fn desktop_app_not_running_is_503() {
    let mut state = test_state("handoff-none");
    state.acp_host = Arc::new(AcpHost::unavailable());
    let app = super::super::build_router(state);
    let response = app
        .oneshot(local_post(
            json!({"sourceChatId": "mobile-claude", "targetEngineId": "claude", "items": transcript()}),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body_json(response).await["code"], "ACP_HOST_UNAVAILABLE");
}

#[tokio::test]
async fn remote_read_only_denies_handoff_before_touching_the_desktop() {
    let upstream = Upstream::new(true, 0);
    let base = spawn_upstream(upstream.clone()).await;
    let name = "handoff-readonly";
    let mut state = test_state(name);
    state.acp_host = Arc::new(AcpHost::fixed(base, TOKEN));
    let tokens = Arc::new(cc_panes_core::services::DeviceTokenService::in_data_dir(
        &test_dir(name),
    ));
    state.web_auth = Arc::new(crate::web_auth::WebAuthStore::with_device_tokens(
        tokens, false,
    ));
    let mut settings = remote_settings();
    settings.web_access.ip_whitelist.clear();
    settings.web_access.remote_read_only = true;
    state.settings_service.update_settings(settings).unwrap();
    let app = super::super::build_router(state);
    let cookie = super::login_cookie(app.clone()).await;
    for dry_run in [false, true] {
        let mut request = local_post(json!({
            "sourceChatId": "mobile-claude", "targetEngineId": "codex-app-server",
            "items": transcript(), "dryRun": dry_run
        }));
        request
            .headers_mut()
            .insert("x-forwarded-for", "100.64.0.5".parse().unwrap());
        request
            .headers_mut()
            .insert(header::COOKIE, cookie.parse().unwrap());
        let response = app.clone().oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
        assert_eq!(body_json(response).await["code"], "READ_ONLY");
    }
    assert!(upstream.seen().is_empty());
}
