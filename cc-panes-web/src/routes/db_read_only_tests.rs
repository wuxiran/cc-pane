//! data.db 只读时的 HTTP 行为（docs/123 S2b）：写路由策略对**每一条** `DbWrite` 路由生效，
//! 在任何副作用之前返回 `503 DB_READ_ONLY`；读路由和不写 data.db 的写路由照常；
//! 桌面迁移完成后不重启即恢复可写。

use std::path::PathBuf;
use std::sync::Arc;

use axum::{
    body::{to_bytes, Body},
    http::{Request, StatusCode},
    Router,
};
use cc_panes_core::{
    models::spec::CreateSpecRequest,
    repository::{Database, HostPlatform, SpecRepository, TodoRepository, LATEST_SCHEMA_VERSION},
    services::{SpecService, TodoService},
};
use serde_json::{json, Value};
use tower::ServiceExt;

use super::{build_router, workflow::workflow_tests::test_state_with_db};
use crate::db_open::fixtures::{set_version, DesktopDb};
use crate::db_open::{open_web_database, EffectiveDbMode};
use crate::route_policy::{RouteClass, RouteMethod, DB_READ_ONLY_CODE, ROUTE_POLICY};

struct Fixture {
    desktop: DesktopDb,
    project: String,
    spec_id: String,
    spec_file: PathBuf,
}

/// 桌面建好一个 spec（文件 + 库记录），再把库改成「比 web 旧一版」。
fn fixture(name: &str) -> Fixture {
    let desktop = DesktopDb::new(name);
    let project_dir = desktop.root.join("project");
    std::fs::create_dir_all(&project_dir).expect("project dir");
    let project = project_dir.to_string_lossy().to_string();
    let spec = {
        let db = Arc::new(Database::new(desktop.path.clone()).expect("desktop db"));
        let todo = Arc::new(TodoService::new(Arc::new(TodoRepository::new(db.clone()))));
        SpecService::new(Arc::new(SpecRepository::new(db)), todo)
            .create_spec(CreateSpecRequest {
                project_path: project.clone(),
                title: "Read Only Probe".to_string(),
                tasks: None,
            })
            .expect("create spec")
    };
    set_version(&desktop.path, LATEST_SCHEMA_VERSION - 1);
    let spec_file = project_dir
        .join(".ccpanes")
        .join("specs")
        .join(&spec.file_name);
    assert!(spec_file.is_file());
    Fixture {
        desktop,
        project,
        spec_id: spec.id,
        spec_file,
    }
}

fn companion_router(fixture: &Fixture) -> (Router, Arc<Database>) {
    let opened = open_web_database(
        &fixture.desktop.path,
        EffectiveDbMode::Follower,
        HostPlatform::default(),
    )
    .expect("open companion");
    let (mut state, _root) = test_state_with_db("db-read-only", opened.database.clone());
    state.db_access = opened.access;
    (build_router(state), opened.database)
}

fn request(method: &str, uri: &str, body: Option<Value>) -> Request<Body> {
    let builder = Request::builder().method(method).uri(uri);
    match body {
        Some(body) => builder
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap(),
        None => builder.body(Body::empty()).unwrap(),
    }
}

async fn send(router: &Router, request: Request<Body>) -> (StatusCode, Value) {
    let response = router.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

fn spec_rows(db: &Database, id: &str) -> i64 {
    db.read::<_, String>(|conn| {
        conn.query_row("SELECT COUNT(*) FROM specs WHERE id = ?1", [id], |row| {
            row.get(0)
        })
        .map_err(|e| e.to_string())
    })
    .expect("count")
}

fn assert_read_only_rejection(status: StatusCode, body: &Value, what: &str) {
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{what}: {body}");
    assert_eq!(body["code"], DB_READ_ONLY_CODE, "{what}");
    assert_eq!(body["reason"], "schemaOlder", "{what}");
    assert_eq!(body["schemaVersion"], LATEST_SCHEMA_VERSION - 1, "{what}");
    assert!(
        body["message"]
            .as_str()
            .unwrap_or_default()
            .contains("start the CC-Panes desktop app"),
        "{what}: {body}"
    );
}

/// 路由模板 → 一个能匹配它的具体路径。
fn concrete(path: &str) -> String {
    path.split('/')
        .map(|segment| {
            if segment.starts_with("{*") {
                "x/y".to_string()
            } else if segment.starts_with('{') {
                "x".to_string()
            } else {
                segment.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("/")
}

/// 表里每一条 `DbWrite`、`DbCacheRebuild` 路由都真的经过守卫：只读时一律 503，handler 不执行。
#[tokio::test]
async fn every_db_write_route_is_rejected_while_read_only() {
    let fx = fixture("every-route");
    let (router, _db) = companion_router(&fx);
    let mut checked = 0;
    for entry in ROUTE_POLICY.iter().filter(|entry| {
        matches!(
            entry.class,
            RouteClass::DbWrite | RouteClass::DbCacheRebuild
        )
    }) {
        assert_ne!(entry.method, RouteMethod::Any, "{}", entry.path);
        let uri = concrete(entry.path);
        let (status, body) = send(
            &router,
            request(entry.method.as_str(), &uri, Some(json!({}))),
        )
        .await;
        assert_read_only_rejection(status, &body, &format!("{} {uri}", entry.method.as_str()));
        checked += 1;
    }
    assert!(checked >= 60, "{checked}");
}

/// Codex S2 第二轮 #4 的 spec 场景：只读时删除 / 归档 / 改内容都在任何文件副作用之前被拒。
#[tokio::test]
async fn read_only_spec_mutations_have_no_file_side_effects() {
    let fx = fixture("spec");
    let (router, db) = companion_router(&fx);
    let content_before = std::fs::read_to_string(&fx.spec_file).expect("spec file");
    let query = format!("projectPath={}", urlencoding::encode(&fx.project));

    let (status, body) = send(
        &router,
        request(
            "DELETE",
            &format!("/api/specs/{}?{query}", fx.spec_id),
            None,
        ),
    )
    .await;
    assert_read_only_rejection(status, &body, "delete spec");
    let (status, body) = send(
        &router,
        request(
            "PATCH",
            &format!("/api/specs/{}", fx.spec_id),
            Some(json!({"status": "archived"})),
        ),
    )
    .await;
    assert_read_only_rejection(status, &body, "archive spec");
    let (status, body) = send(
        &router,
        request(
            "PUT",
            &format!("/api/specs/{}/content", fx.spec_id),
            Some(json!({"projectPath": fx.project, "content": "overwritten"})),
        ),
    )
    .await;
    assert_read_only_rejection(status, &body, "save spec");

    assert_eq!(
        std::fs::read_to_string(&fx.spec_file).expect("spec file still there"),
        content_before
    );
    assert!(!fx.spec_file.parent().unwrap().join("archived").exists());
    assert_eq!(spec_rows(&db, &fx.spec_id), 1);

    // 读照常可用，包括用 POST 承载的查询。
    let (status, specs) = send(
        &router,
        request("GET", &format!("/api/specs?{query}"), None),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{specs}");
    assert_eq!(specs.as_array().map(Vec::len), Some(1));
    let (status, body) = send(
        &router,
        request("POST", "/api/todos/query", Some(json!({}))),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

/// 不写 data.db 的写路由（这里是记忆库）只读期间照常。
#[tokio::test]
async fn write_allowed_routes_still_work_while_read_only() {
    let fx = fixture("write-allowed");
    let (router, _db) = companion_router(&fx);
    let (status, body) = send(
        &router,
        request(
            "POST",
            "/api/memories",
            Some(json!({"title": "kept", "content": "memory.db is not data.db"})),
        ),
    )
    .await;
    assert_ne!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert_ne!(body["code"], DB_READ_ONLY_CODE);
}

#[tokio::test]
async fn writes_resume_without_restart_once_the_desktop_migrates() {
    let fx = fixture("recover");
    let (router, db) = companion_router(&fx);
    let query = format!("projectPath={}", urlencoding::encode(&fx.project));
    let delete = || {
        request(
            "DELETE",
            &format!("/api/specs/{}?{query}", fx.spec_id),
            None,
        )
    };
    let (status, _) = send(&router, delete()).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);

    set_version(&fx.desktop.path, LATEST_SCHEMA_VERSION);
    let (status, body) = send(&router, delete()).await;
    assert!(status.is_success(), "{status} {body}");
    assert!(!fx.spec_file.exists());
    assert_eq!(spec_rows(&db, &fx.spec_id), 0);
}

#[tokio::test]
async fn health_reports_read_only_without_paths() {
    let fx = fixture("health");
    let (router, _db) = companion_router(&fx);
    let (status, body) = send(&router, request("GET", "/api/health", None)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["dbReadOnly"], true);
    assert_eq!(body["dbReadOnlyReason"], "schemaOlder");
    assert_eq!(body["schemaVersion"], LATEST_SCHEMA_VERSION - 1);
    assert!(!body
        .to_string()
        .contains(&fx.desktop.root.to_string_lossy().to_string()));
}
