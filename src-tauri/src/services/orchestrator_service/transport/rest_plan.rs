//! REST plan-as-memory（docs/121 1.10）：`/api/plan/{tag,recent,search,archive}`，
//! plan 档案与项目记忆双写。
use super::*;

/// `plan-recorded` payload，前端契约。
pub(super) fn plan_recorded_payload(plan_id: i64, archived_path: &str) -> serde_json::Value {
    serde_json::json!({
        "planId": plan_id,
        "archivedPath": archived_path,
    })
}

// ============ Plan-as-memory handlers ============

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct PlanTagBody {
    session_id: Option<String>,
    workspace_name: Option<String>,
    #[serde(default)]
    #[allow(dead_code)]
    workspace_path: Option<String>, // 兜底信息，目前不直接使用（通过 task_binding 反查更可信）
    project_path: String,
    plan_path: String,
    archived_path: String,
    tag: cc_panes_core::models::plan::PlanTag,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct PlanRecentQuery {
    workspace_name: Option<String>,
    project_path: String,
    #[serde(default)]
    limit: Option<i64>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct PlanSearchBody {
    session_id: String,
    workspace_name: Option<String>,
    project_path: String,
    keyword: String,
    #[serde(default)]
    limit: Option<i64>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct PlanSetArchivedBody {
    id: i64,
    archived: bool,
}

pub(super) async fn handle_plan_tag(
    headers: HeaderMap,
    State(state): State<AppState>,
    Json(req): Json<PlanTagBody>,
) -> impl IntoResponse {
    if !verify_token(&headers, &state.token.current()) {
        return (
            StatusCode::UNAUTHORIZED,
            Json(serde_json::json!(ApiError {
                error: "Invalid or missing Bearer token".to_string()
            })),
        );
    }
    if !check_rate_limit(&state.last_request_times, RestEndpoint::PlanTag) {
        return (
            StatusCode::TOO_MANY_REQUESTS,
            Json(serde_json::json!(ApiError {
                error: "Rate limit exceeded".to_string()
            })),
        );
    }

    // 通过 session_id 反查 task_binding，可信地拿到 workspace_name + project_path
    let (workspace_name, project_path, task_binding_id) =
        if let Some(sid) = req.session_id.as_deref() {
            match state.task_binding_service.find_by_session_id(sid) {
                Ok(Some(tb)) => (
                    tb.workspace_name.clone(),
                    tb.project_path.clone(),
                    Some(tb.id.clone()),
                ),
                _ => (req.workspace_name.clone(), req.project_path.clone(), None),
            }
        } else {
            (req.workspace_name.clone(), req.project_path.clone(), None)
        };

    let upsert_req = cc_panes_core::models::plan::UpsertPlanRequest {
        task_binding_id,
        workspace_name,
        project_path,
        session_id: req.session_id.clone(),
        plan_path: req.plan_path.clone(),
        archived_path: req.archived_path.clone(),
        tag: req.tag,
    };
    let mut memory_req = upsert_req.clone();
    memory_req.tag.clamp();

    match state.plan_archive_service.upsert_plan(upsert_req) {
        Ok(plan_id) => {
            if let Err(e) = record_plan_as_memory(&state, plan_id, &memory_req) {
                warn!(plan_id, err = %e, "plan-as-memory dual write failed");
            }
            let _ = state.ui.emit(
                events::PLAN_RECORDED,
                &plan_recorded_payload(plan_id, &req.archived_path),
            );
            (
                StatusCode::OK,
                Json(serde_json::json!({ "success": true, "planId": plan_id })),
            )
        }
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!(ApiError {
                error: e.to_string()
            })),
        ),
    }
}

fn record_plan_as_memory(
    state: &AppState,
    plan_id: i64,
    plan: &cc_panes_core::models::plan::UpsertPlanRequest,
) -> Result<(), String> {
    let plan_id_tag = format!("plan-id:{}", plan_id);
    let title = plan
        .tag
        .intent
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|intent| limit_chars(&format!("Plan: {}", intent), 200))
        .unwrap_or_else(|| format!("Plan {}", plan_id));
    let content = format_plan_memory_content(plan_id, plan);
    let mut tags = vec![
        "plan".to_string(),
        "plan-as-memory".to_string(),
        plan_id_tag.clone(),
    ];
    for tag in &plan.tag.tags {
        let trimmed = tag.trim();
        if !trimmed.is_empty() && !tags.iter().any(|existing| existing == trimmed) {
            tags.push(trimmed.to_string());
        }
    }
    let importance = match plan.tag.risk.as_deref() {
        Some("high") => 5,
        Some("med") => 4,
        Some("low") => 3,
        _ => 4,
    };

    let existing = state.memory_service.search(MemoryQuery {
        scope: Some(MemoryScope::Project),
        project_path: Some(plan.project_path.clone()),
        tags: Some(vec![plan_id_tag]),
        limit: Some(1),
        ..Default::default()
    })?;

    if let Some(memory) = existing.items.first() {
        state.memory_service.update(
            &memory.id,
            UpdateMemoryRequest {
                title: Some(title),
                content: Some(content),
                category: Some(MemoryCategory::Plan),
                importance: Some(importance),
                tags: Some(tags),
            },
        )?;
        return Ok(());
    }

    state.memory_service.store(StoreMemoryRequest {
        title,
        content,
        scope: Some(MemoryScope::Project),
        category: Some(MemoryCategory::Plan),
        importance: Some(importance),
        workspace_name: plan.workspace_name.clone(),
        project_path: Some(plan.project_path.clone()),
        session_id: plan.session_id.clone(),
        tags: Some(tags),
        source: Some("plan_archive".to_string()),
    })?;

    Ok(())
}

fn format_plan_memory_content(
    plan_id: i64,
    plan: &cc_panes_core::models::plan::UpsertPlanRequest,
) -> String {
    let mut lines = vec![format!("Plan record id: {}", plan_id)];
    if let Some(intent) = plan.tag.intent.as_deref().map(str::trim) {
        if !intent.is_empty() {
            lines.push(format!("Intent: {}", intent));
        }
    }
    if !plan.tag.tags.is_empty() {
        lines.push(format!("Tags: {}", plan.tag.tags.join(", ")));
    }
    if !plan.tag.scope.is_empty() {
        lines.push(format!("Scope: {}", plan.tag.scope.join(", ")));
    }
    if let Some(risk) = plan.tag.risk.as_deref().map(str::trim) {
        if !risk.is_empty() {
            lines.push(format!("Risk: {}", risk));
        }
    }
    if let Some(followups) = plan.tag.followups.as_deref().map(str::trim) {
        if !followups.is_empty() {
            lines.push(format!("Followups: {}", followups));
        }
    }
    lines.push(format!("Original plan path: {}", plan.plan_path));
    lines.push(format!("Archived plan path: {}", plan.archived_path));
    lines.join("\n")
}

fn limit_chars(value: &str, max_bytes: usize) -> String {
    if value.len() <= max_bytes {
        value.to_string()
    } else {
        let mut out = String::new();
        for ch in value.chars() {
            if out.len() + ch.len_utf8() > max_bytes {
                break;
            }
            out.push(ch);
        }
        out
    }
}

pub(super) async fn handle_plan_recent(
    headers: HeaderMap,
    State(state): State<AppState>,
    Query(q): Query<PlanRecentQuery>,
) -> impl IntoResponse {
    if !verify_token(&headers, &state.token.current()) {
        return (
            StatusCode::UNAUTHORIZED,
            Json(serde_json::json!(ApiError {
                error: "Invalid or missing Bearer token".to_string()
            })),
        );
    }
    let limit = q.limit.unwrap_or(1).clamp(1, 20);
    match state.plan_archive_service.list_recent_for_session_start(
        q.workspace_name.as_deref(),
        &q.project_path,
        limit,
    ) {
        Ok(items) => (StatusCode::OK, Json(serde_json::json!({ "plans": items }))),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!(ApiError {
                error: e.to_string()
            })),
        ),
    }
}

pub(super) async fn handle_plan_search(
    headers: HeaderMap,
    State(state): State<AppState>,
    Json(req): Json<PlanSearchBody>,
) -> impl IntoResponse {
    if !verify_token(&headers, &state.token.current()) {
        return (
            StatusCode::UNAUTHORIZED,
            Json(serde_json::json!(ApiError {
                error: "Invalid or missing Bearer token".to_string()
            })),
        );
    }
    if !check_rate_limit(&state.last_request_times, RestEndpoint::PlanSearch) {
        return (
            StatusCode::TOO_MANY_REQUESTS,
            Json(serde_json::json!(ApiError {
                error: "Rate limit exceeded".to_string()
            })),
        );
    }
    let limit = req.limit.unwrap_or(3).clamp(1, 20);
    match state.plan_archive_service.search_for_recall(
        &req.session_id,
        req.workspace_name.as_deref(),
        &req.project_path,
        &req.keyword,
        limit,
    ) {
        Ok(items) => (StatusCode::OK, Json(serde_json::json!({ "plans": items }))),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!(ApiError {
                error: e.to_string()
            })),
        ),
    }
}

pub(super) async fn handle_plan_set_archived(
    headers: HeaderMap,
    State(state): State<AppState>,
    Json(req): Json<PlanSetArchivedBody>,
) -> impl IntoResponse {
    if !verify_token(&headers, &state.token.current()) {
        return (
            StatusCode::UNAUTHORIZED,
            Json(serde_json::json!(ApiError {
                error: "Invalid or missing Bearer token".to_string()
            })),
        );
    }
    match state
        .plan_archive_service
        .set_archived(req.id, req.archived)
    {
        Ok(()) => (StatusCode::OK, Json(serde_json::json!({ "success": true }))),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!(ApiError {
                error: e.to_string()
            })),
        ),
    }
}
