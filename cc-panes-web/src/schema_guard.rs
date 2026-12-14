//! data.db 只读时的请求守卫与状态（docs/123 S2b，Codex S2 审阅第 2、5 条）。
//!
//! follower 因 schema 不在窗口内而只读时，依赖 data.db 的写请求必须在**任何副作用之前**
//! 被拒（`503 SCHEMA_READ_ONLY`），否则会出现「文件已删、库记录还在」这类半截写入。
//! 状态放在 [`AppState::schema_access`](crate::state::AppState)，每次判断都重查一次版本
//! （一条 `MAX(version)` 查询），所以桌面迁移完成后无需重启 web 就恢复可写。

use std::sync::Arc;
use std::time::Duration;

use axum::{
    body::Body,
    extract::State,
    http::{Method, Request, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
    Json,
};
use cc_panes_core::repository::{Database, FollowerAccess, FollowerStatus, ReadOnlyReason};
use tracing::warn;

use crate::state::AppState;

/// 只读时拒绝写请求的错误码。
pub const SCHEMA_READ_ONLY_CODE: &str = "SCHEMA_READ_ONLY";

/// 写入落到 data.db 的路由前缀（按路径段匹配）。只拦写方法，GET 照常。
///
/// 没列进来的写路由不碰 data.db（工作空间、技能、MCP、文件系统、git 等都是文件 / 进程操作）。
/// `POST /api/sessions` 也不在内：建 PTY 是它的主效果，launch history 记录是尽力而为
/// （失败只记日志），只读期间仍允许开终端。
pub const DB_BACKED_WRITE_PREFIXES: &[&str] = &[
    "/api/launch-history",
    "/api/terminal-sessions",
    "/api/layout-snapshot",
    "/api/runner/profiles",
    "/api/runner/instances",
    "/api/usage-stats",
    "/api/session-index",
    "/api/projects",
    "/api/todos",
    "/api/todo-subtasks",
    "/api/specs",
    "/api/task-bindings",
    "/api/plan-collaboration",
];

/// 只读期间后台写任务重查 data.db 是否已可写的间隔。
pub const BACKGROUND_RECHECK_INTERVAL: Duration = Duration::from_secs(15);

/// 用 POST 承载的只读查询（请求体太大不适合放 query string）。
const READ_ONLY_POST_SUFFIXES: &[&str] = &["/query"];

/// web 进程的 data.db 访问状态。非 follower（migrate 模式、内存库、测试）恒可写。
#[derive(Clone, Default)]
pub struct SchemaAccess {
    database: Option<Arc<Database>>,
}

impl SchemaAccess {
    pub fn for_database(database: &Arc<Database>) -> Self {
        Self {
            database: database.follower_status().map(|_| database.clone()),
        }
    }

    /// 重查一次版本并按窗口升降级；重查失败时退回上次确认的状态。非 follower 返回 `None`。
    pub fn current(&self) -> Option<FollowerStatus> {
        let database = self.database.as_ref()?;
        match database.refresh_follower() {
            Ok(status) => status,
            Err(error) => {
                warn!(err = %error, "Failed to re-check data.db schema window");
                database.follower_status()
            }
        }
    }
}

/// 这个请求会写 data.db 吗？
pub fn is_db_backed_write(method: &Method, path: &str) -> bool {
    if matches!(*method, Method::GET | Method::HEAD | Method::OPTIONS) {
        return false;
    }
    if *method == Method::POST && READ_ONLY_POST_SUFFIXES.iter().any(|s| path.ends_with(s)) {
        return false;
    }
    DB_BACKED_WRITE_PREFIXES.iter().any(|prefix| {
        path.strip_prefix(prefix)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
    })
}

fn reason_label(status: &FollowerStatus) -> Option<&'static str> {
    match status.access {
        FollowerAccess::ReadWrite => None,
        FollowerAccess::ReadOnly(ReadOnlyReason::SchemaOlder) => Some("older"),
        FollowerAccess::ReadOnly(ReadOnlyReason::SchemaNewer) => Some("newer"),
    }
}

/// 给用户看的处理办法。
pub fn read_only_message(status: &FollowerStatus) -> String {
    match status.access {
        FollowerAccess::ReadOnly(ReadOnlyReason::SchemaNewer) => format!(
            "CC-Panes Web is read-only: data.db (schema v{}) was upgraded by a newer desktop app \
             (this web supports up to v{}). Update CC-Panes so the web server matches the desktop.",
            status.schema_version, status.max
        ),
        _ => format!(
            "CC-Panes Web is read-only: data.db (schema v{}) is older than this web server needs \
             (v{}). Start the CC-Panes desktop app to finish upgrading the database; writes \
             resume automatically afterwards.",
            status.schema_version, status.min
        ),
    }
}

fn read_only_response(status: &FollowerStatus) -> Response {
    (
        StatusCode::SERVICE_UNAVAILABLE,
        Json(serde_json::json!({
            "code": SCHEMA_READ_ONLY_CODE,
            "message": read_only_message(status),
            "reason": reason_label(status),
            "schemaVersion": status.schema_version,
            "minSchemaVersion": status.min,
            "maxSchemaVersion": status.max,
        })),
    )
        .into_response()
}

async fn current_status(access: &SchemaAccess) -> Option<FollowerStatus> {
    let access = access.clone();
    tokio::task::spawn_blocking(move || access.current())
        .await
        .ok()
        .flatten()
}

/// 路由守卫：只读期间拒绝依赖 data.db 的写请求，handler 一行都不执行。
pub async fn guard(State(state): State<AppState>, request: Request<Body>, next: Next) -> Response {
    if is_db_backed_write(request.method(), request.uri().path()) {
        if let Some(status) = current_status(&state.schema_access)
            .await
            .filter(FollowerStatus::is_read_only)
        {
            return read_only_response(&status);
        }
    }
    next.run(request).await
}

/// `/api/health` 里的 schema 字段（公开探针：只给版本号和原因，不给路径）。
pub fn health_fields(status: Option<&FollowerStatus>) -> serde_json::Value {
    serde_json::json!({
        "schemaReadOnly": status.is_some_and(FollowerStatus::is_read_only),
        "schemaReadOnlyReason": status.and_then(reason_label),
        "schemaVersion": status.map(|s| s.schema_version),
    })
}

pub async fn health_status(access: &SchemaAccess) -> Option<FollowerStatus> {
    current_status(access).await
}

/// 等到 data.db 可写（非 follower 立即返回）。只写库的后台任务（会话索引、用量统计）
/// 用它推迟启动，只读期间不跑。
pub async fn wait_until_writable(access: SchemaAccess, poll: Duration) {
    while current_status(&access)
        .await
        .is_some_and(|status| status.is_read_only())
    {
        tokio::time::sleep(poll).await;
    }
}
