//! 只读 follower 下的 HTTP 行为（Codex S2 审阅第 2、5、8 条）：依赖 data.db 的写请求在
//! 任何副作用之前被 `503 SCHEMA_READ_ONLY` 拒绝；桌面迁移完成后不重启即恢复可写。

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
use crate::db_open::{open_web_database, EffectiveDbMode};

struct Fixture {
    root: PathBuf,
    db_path: PathBuf,
    project: String,
    spec_id: String,
    spec_file: PathBuf,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// 建好一个 spec（文件 + 库记录），再把库截成「比 web 旧一版」，模拟桌面还没升级完。
fn fixture(name: &str) -> Fixture {
    let root = std::env::temp_dir().join(format!(
        "cc-panes-web-schema-ro-{name}-{}-{}",
        std::process::id(),
        rand::random::<u64>()
    ));
    let project_dir = root.join("project");
    std::fs::create_dir_all(&project_dir).expect("project dir");
    let project = project_dir.to_string_lossy().to_string();
    let db_path = root.join("data.db");
    let db = Arc::new(Database::new(db_path.clone()).expect("desktop db"));
    let todo = Arc::new(TodoService::new(Arc::new(TodoRepository::new(db.clone()))));
    let spec = SpecService::new(Arc::new(SpecRepository::new(db.clone())), todo)
        .create_spec(CreateSpecRequest {
            project_path: project.clone(),
            title: "Read Only Probe".to_string(),
            tasks: None,
        })
        .expect("create spec");
    db.connection()
        .expect("conn")
        .execute(
            "DELETE FROM schema_migrations WHERE version = ?1",
            [LATEST_SCHEMA_VERSION],
        )
        .expect("pretend the desktop has not migrated yet");
    let spec_file = project_dir
        .join(".ccpanes")
        .join("specs")
        .join(&spec.file_name);
    assert!(spec_file.is_file());
    Fixture {
        root,
        db_path,
        project,
        spec_id: spec.id,
        spec_file,
    }
}

fn follower_router(fixture: &Fixture) -> (Router, Arc<Database>) {
    let opened = open_web_database(
        &fixture.db_path,
        EffectiveDbMode::Follower,
        HostPlatform::default(),
    )
    .expect("open follower");
    let database = opened.database;
    let (state, _root) = test_state_with_db("schema-ro", database.clone());
    (build_router(state), database)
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
    db.connection()
        .expect("conn")
        .query_row("SELECT COUNT(*) FROM specs WHERE id = ?1", [id], |row| {
            row.get(0)
        })
        .expect("count")
}

fn assert_read_only_rejection(status: StatusCode, body: &Value) {
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert_eq!(body["code"], "SCHEMA_READ_ONLY");
    assert_eq!(body["reason"], "older");
    assert_eq!(body["schemaVersion"], LATEST_SCHEMA_VERSION - 1);
    assert!(body["message"]
        .as_str()
        .unwrap()
        .contains("Start the CC-Panes desktop app"));
}

#[tokio::test]
async fn read_only_spec_mutations_are_rejected_before_any_file_side_effect() {
    let fx = fixture("spec");
    let (router, db) = follower_router(&fx);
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
    assert_read_only_rejection(status, &body);

    let (status, body) = send(
        &router,
        request(
            "PATCH",
            &format!("/api/specs/{}", fx.spec_id),
            Some(json!({"status": "archived"})),
        ),
    )
    .await;
    assert_read_only_rejection(status, &body);

    let (status, body) = send(
        &router,
        request(
            "PUT",
            &format!("/api/specs/{}/content", fx.spec_id),
            Some(json!({"projectPath": fx.project, "content": "overwritten"})),
        ),
    )
    .await;
    assert_read_only_rejection(status, &body);

    // 没有任何副作用：文件原地、内容不变、没被归档，库记录还在。
    assert_eq!(
        std::fs::read_to_string(&fx.spec_file).expect("spec file still there"),
        content_before
    );
    assert!(!fx.spec_file.parent().unwrap().join("archived").exists());
    assert_eq!(spec_rows(&db, &fx.spec_id), 1);

    // 读照常可用。
    let (status, specs) = send(
        &router,
        request("GET", &format!("/api/specs?{query}"), None),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{specs}");
    assert_eq!(specs.as_array().map(Vec::len), Some(1));
}

#[tokio::test]
async fn writes_resume_without_restart_once_the_desktop_migrates() {
    let fx = fixture("recover");
    let (router, db) = follower_router(&fx);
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

    let desktop = Database::new(fx.db_path.clone()).expect("desktop finishes migrating");
    let (status, body) = send(&router, delete()).await;
    assert!(status.is_success(), "{status} {body}");
    assert!(!fx.spec_file.exists());
    assert_eq!(spec_rows(&db, &fx.spec_id), 0);
    drop(desktop);
}

#[tokio::test]
async fn health_reports_schema_read_only_without_paths() {
    let fx = fixture("health");
    let (router, _db) = follower_router(&fx);
    let (status, body) = send(&router, request("GET", "/api/health", None)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["schemaReadOnly"], true);
    assert_eq!(body["schemaReadOnlyReason"], "older");
    assert_eq!(body["schemaVersion"], LATEST_SCHEMA_VERSION - 1);
    assert!(!body
        .to_string()
        .contains(&fx.root.to_string_lossy().to_string()));

    let _desktop = Database::new(fx.db_path.clone()).expect("migrate");
    let (_, body) = send(&router, request("GET", "/api/health", None)).await;
    assert_eq!(body["schemaReadOnly"], false);
    assert_eq!(body["schemaReadOnlyReason"], Value::Null);
}

#[tokio::test]
async fn background_writers_wait_until_the_database_is_writable() {
    let fx = fixture("background");
    let opened = open_web_database(
        &fx.db_path,
        EffectiveDbMode::Follower,
        HostPlatform::default(),
    )
    .expect("open");
    let access = crate::schema_guard::SchemaAccess::for_database(&opened.database);
    assert!(access.current().is_some_and(|s| s.is_read_only()));
    let waiter = tokio::spawn(crate::schema_guard::wait_until_writable(
        access,
        std::time::Duration::from_millis(20),
    ));
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    assert!(!waiter.is_finished(), "must keep waiting while read-only");
    let _desktop = Database::new(fx.db_path.clone()).expect("migrate");
    tokio::time::timeout(std::time::Duration::from_secs(5), waiter)
        .await
        .expect("finishes once writable")
        .expect("join");
}

#[test]
fn db_backed_write_classification() {
    use crate::schema_guard::is_db_backed_write;
    use axum::http::Method;
    let cases = [
        (Method::DELETE, "/api/specs/abc", true),
        (Method::PATCH, "/api/specs/abc", true),
        (Method::PUT, "/api/specs/abc/content", true),
        (Method::POST, "/api/todos", true),
        (Method::POST, "/api/task-bindings/x/verification/run", true),
        (Method::PUT, "/api/layout-snapshot", true),
        (Method::GET, "/api/specs", false),
        (Method::POST, "/api/todos/query", false),
        (Method::POST, "/api/task-bindings/query", false),
        (Method::POST, "/api/specsx", false),
        (Method::PUT, "/api/skills", false),
        (Method::POST, "/api/sessions", false),
        (Method::POST, "/api/fs/write", false),
    ];
    for (method, path, expected) in cases {
        assert_eq!(
            is_db_backed_write(&method, path),
            expected,
            "{method} {path}"
        );
    }
}

#[test]
fn non_follower_databases_are_always_writable() {
    let db = Arc::new(Database::new_fallback().expect("db"));
    let access = crate::schema_guard::SchemaAccess::for_database(&db);
    assert!(!access.current().is_some_and(|s| s.is_read_only()));
    assert!(access.current().is_none());
}
