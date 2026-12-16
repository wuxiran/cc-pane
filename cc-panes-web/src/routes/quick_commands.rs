use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    Json,
};
use cc_panes_core::models::{QuickCommand, QuickCommandDraft};
use serde::Deserialize;
use std::path::PathBuf;

use crate::state::AppState;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectQuickCommandsQuery {
    pub project_path: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveProjectQuickCommandsRequest {
    pub project_path: String,
    pub commands: Vec<QuickCommand>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceQuickCommandsQuery {
    pub workspace_name: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveWorkspaceQuickCommandsRequest {
    pub workspace_name: String,
    pub commands: Vec<QuickCommand>,
}

fn workspace_dir(state: &AppState, name: &str) -> Result<PathBuf, (StatusCode, String)> {
    let name = name.trim();
    if name.is_empty() || name.contains(['/', '\\']) || name.contains("..") {
        return Err(service_error(format!("Invalid workspace name '{}'", name)));
    }
    Ok(state.workspace_service.workspace_dir(name))
}

/// Workspace layer (docs/98): default place for quick commands shared by a set of projects.
pub async fn list_workspace_quick_commands(
    State(state): State<AppState>,
    Query(query): Query<WorkspaceQuickCommandsQuery>,
) -> Result<Json<Vec<QuickCommand>>, (StatusCode, String)> {
    let dir = workspace_dir(&state, &query.workspace_name)?;
    state
        .quick_command_service
        .list_workspace(&dir)
        .map(Json)
        .map_err(service_error)
}

pub async fn save_workspace_quick_commands(
    State(state): State<AppState>,
    Json(request): Json<SaveWorkspaceQuickCommandsRequest>,
) -> Result<Json<Vec<QuickCommand>>, (StatusCode, String)> {
    let dir = workspace_dir(&state, &request.workspace_name)?;
    state
        .quick_command_service
        .save_workspace(&dir, request.commands)
        .map(Json)
        .map_err(service_error)
}

fn service_error(error: impl ToString) -> (StatusCode, String) {
    (StatusCode::BAD_REQUEST, error.to_string())
}

pub async fn list_quick_commands(
    State(state): State<AppState>,
) -> Result<Json<Vec<QuickCommand>>, (StatusCode, String)> {
    Ok(Json(state.quick_command_service.list_global()))
}

pub async fn create_quick_command(
    State(state): State<AppState>,
    Json(draft): Json<QuickCommandDraft>,
) -> Result<(StatusCode, Json<QuickCommand>), (StatusCode, String)> {
    let command = state
        .quick_command_service
        .create_global(draft)
        .map_err(service_error)?;
    Ok((StatusCode::CREATED, Json(command)))
}

pub async fn update_quick_command(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(draft): Json<QuickCommandDraft>,
) -> Result<Json<QuickCommand>, (StatusCode, String)> {
    state
        .quick_command_service
        .update_global(&id, draft)
        .map(Json)
        .map_err(service_error)
}

pub async fn delete_quick_command(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<StatusCode, (StatusCode, String)> {
    state
        .quick_command_service
        .delete_global(&id)
        .map_err(service_error)?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn list_project_quick_commands(
    State(state): State<AppState>,
    Query(query): Query<ProjectQuickCommandsQuery>,
) -> Result<Json<Vec<QuickCommand>>, (StatusCode, String)> {
    state
        .quick_command_service
        .list_project(&PathBuf::from(query.project_path))
        .map(Json)
        .map_err(service_error)
}

pub async fn save_project_quick_commands(
    State(state): State<AppState>,
    Json(request): Json<SaveProjectQuickCommandsRequest>,
) -> Result<Json<Vec<QuickCommand>>, (StatusCode, String)> {
    state
        .quick_command_service
        .save_project(&PathBuf::from(request.project_path), request.commands)
        .map(Json)
        .map_err(service_error)
}

#[cfg(test)]
#[path = "quick_commands_tests.rs"]
mod tests;
