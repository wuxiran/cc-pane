//! 写许可的范围（Codex S2b 复审 MUST-FIX 2、3）：
//! - 许可在读完请求体之后才取，慢上传不挡权限切换；
//! - 客户端断开（请求 future 被丢弃）时许可跟着 handler 走，切换等 handler 真正结束；
//! - 重建缓存的路由放行后不持许可；
//! - 切换在等在途写请求时，新请求立刻 503（「待只读」）。

use std::sync::Arc;
use std::time::Duration;

use axum::{
    body::{Body, Bytes},
    http::{Request, StatusCode},
    middleware,
    routing::post,
    Router,
};
use cc_panes_core::repository::{
    FollowerAccess, HostPlatform, ReadOnlyReason, LATEST_SCHEMA_VERSION,
};
use futures_util::StreamExt;
use tokio::sync::Notify;
use tower::ServiceExt;

use super::workflow::workflow_tests::test_state_with_db;
use crate::db_open::fixtures::{set_version, DesktopDb};
use crate::db_open::{open_web_database, EffectiveDbMode, WebDatabase};
use crate::route_policy::{self, DB_READ_ONLY_CODE};

const DB_WRITE_PATH: &str = "/api/todos";
const CACHE_REBUILD_PATH: &str = "/api/usage-stats/refresh";

struct Harness {
    desktop: DesktopDb,
    opened: WebDatabase,
    router: Router,
    started: Arc<Notify>,
    release: Arc<Notify>,
    _root: std::path::PathBuf,
}

/// `DB_WRITE_PATH`（`DbWrite`）和 `CACHE_REBUILD_PATH`（`DbCacheRebuild`）挂同一个 handler：
/// 读完请求体、通知已开始、等放行。外面套真正的路由守卫。
fn harness(name: &str) -> Harness {
    let desktop = DesktopDb::new(name);
    let opened = open_web_database(
        &desktop.path,
        EffectiveDbMode::Follower,
        HostPlatform::default(),
    )
    .expect("open companion");
    let (mut state, root) = test_state_with_db(name, opened.database.clone());
    state.db_access = opened.access.clone();
    let started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let handler = {
        let (started, release) = (started.clone(), release.clone());
        move |_body: Bytes| {
            let (started, release) = (started.clone(), release.clone());
            async move {
                started.notify_one();
                release.notified().await;
                StatusCode::NO_CONTENT
            }
        }
    };
    let router = Router::new()
        .route(DB_WRITE_PATH, post(handler.clone()))
        .route(CACHE_REBUILD_PATH, post(handler))
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            route_policy::guard,
        ))
        .with_state(state);
    Harness {
        desktop,
        opened,
        router,
        started,
        release,
        _root: root,
    }
}

fn post_to(path: &str, body: Body) -> Request<Body> {
    Request::builder()
        .method("POST")
        .uri(path)
        .header("content-type", "application/json")
        .body(body)
        .expect("request")
}

fn access_of(opened: &WebDatabase) -> FollowerAccess {
    opened.access.status().expect("restricted").access
}

async fn started(h: &Harness) {
    tokio::time::timeout(Duration::from_secs(5), h.started.notified())
        .await
        .expect("handler started");
}

/// 桌面迁到更新的版本后，切换要多久（`None` = 2 s 内没完成）。
async fn transition_within_2s(h: &Harness) -> Option<FollowerAccess> {
    set_version(&h.desktop.path, LATEST_SCHEMA_VERSION + 1);
    tokio::time::timeout(Duration::from_secs(2), h.opened.access.refresh())
        .await
        .ok()
        .map(|status| status.expect("restricted").access)
}

const NEWER: FollowerAccess = FollowerAccess::ReadOnly(ReadOnlyReason::SchemaNewer);

/// MUST-FIX 3：请求 future 被丢弃（客户端断开）后 handler 仍在跑；许可必须活到它结束，
/// 期间连接保持可写、切换等着。
#[tokio::test]
async fn cancelled_request_keeps_its_permit_until_the_handler_finishes() {
    let h = harness("permit-cancel");
    let call = tokio::spawn(
        h.router
            .clone()
            .oneshot(post_to(DB_WRITE_PATH, Body::from("{}"))),
    );
    started(&h).await;
    call.abort();
    assert!(call.await.expect_err("aborted").is_cancelled());

    set_version(&h.desktop.path, LATEST_SCHEMA_VERSION + 1);
    let access = h.opened.access.clone();
    let refresh = tokio::spawn(async move { access.refresh().await });
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(
        !refresh.is_finished(),
        "transition waits for the still-running handler"
    );
    assert!(
        h.opened.database.follower_status().unwrap().access == FollowerAccess::ReadWrite,
        "connection stays writable for the in-flight handler"
    );

    h.release.notify_one();
    let status = tokio::time::timeout(Duration::from_secs(5), refresh)
        .await
        .expect("transition completes once the handler ends")
        .expect("join")
        .expect("restricted");
    assert_eq!(status.access, NEWER);
    assert!(h.opened.database.follower_status().unwrap().access != FollowerAccess::ReadWrite);
}

/// MUST-FIX 2：许可在读完请求体之后才取；请求体一直传不完的请求不挡切换。
#[tokio::test]
async fn slow_request_body_does_not_hold_the_write_permit() {
    let h = harness("permit-slow-body");
    let stalled = futures_util::stream::once(async { Ok::<_, std::io::Error>(Bytes::from("{")) })
        .chain(futures_util::stream::pending());
    let call = tokio::spawn(
        h.router
            .clone()
            .oneshot(post_to(DB_WRITE_PATH, Body::from_stream(stalled))),
    );
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(transition_within_2s(&h).await, Some(NEWER));
    assert!(h.opened.database.follower_status().unwrap().access != FollowerAccess::ReadWrite);
    call.abort();
}

/// MUST-FIX 2：重建缓存的路由（可能扫很久）放行后不持许可。
#[tokio::test]
async fn cache_rebuild_route_does_not_hold_the_write_permit() {
    let h = harness("permit-cache-rebuild");
    let call = tokio::spawn(
        h.router
            .clone()
            .oneshot(post_to(CACHE_REBUILD_PATH, Body::from("{}"))),
    );
    started(&h).await;
    assert_eq!(transition_within_2s(&h).await, Some(NEWER));
    h.release.notify_one();
    let response = call.await.expect("join").expect("response");
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
}

/// MUST-FIX 2：切换在等在途写请求时已发布「待只读」：新写请求立刻 503，不排在切换后面；
/// 后台写库任务也立刻停。
#[tokio::test]
async fn pending_read_only_rejects_new_writes_immediately() {
    let h = harness("permit-pending");
    let gate = h.opened.access.background_gate();
    let first = tokio::spawn(
        h.router
            .clone()
            .oneshot(post_to(DB_WRITE_PATH, Body::from("{}"))),
    );
    started(&h).await;

    set_version(&h.desktop.path, LATEST_SCHEMA_VERSION + 1);
    let access = h.opened.access.clone();
    let refresh = tokio::spawn(async move { access.refresh().await });
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(
        !refresh.is_finished(),
        "transition waits for the first write"
    );
    assert_eq!(access_of(&h.opened), NEWER, "read-only published at once");
    assert!(gate().is_none(), "background writers see it at once");

    let second = tokio::time::timeout(
        Duration::from_secs(1),
        h.router
            .clone()
            .oneshot(post_to(DB_WRITE_PATH, Body::from("{}"))),
    )
    .await
    .expect("new write is answered without queueing")
    .expect("response");
    assert_eq!(second.status(), StatusCode::SERVICE_UNAVAILABLE);
    let body = axum::body::to_bytes(second.into_body(), usize::MAX)
        .await
        .expect("body");
    let body: serde_json::Value = serde_json::from_slice(&body).expect("json");
    assert_eq!(body["code"], DB_READ_ONLY_CODE);
    assert_eq!(body["reason"], "schemaNewer");

    h.release.notify_one();
    let first = first.await.expect("join").expect("response");
    assert_eq!(first.status(), StatusCode::NO_CONTENT);
    tokio::time::timeout(Duration::from_secs(5), refresh)
        .await
        .expect("transition completes")
        .expect("join");
    assert!(h.opened.database.follower_status().unwrap().access != FollowerAccess::ReadWrite);
}
