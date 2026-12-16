//! Workspace-scoped Cursor Bridge registries (docs/98 workspace-first).
//!
//! Each workspace owns its own registry folder, `~/.cc-panes/workspaces/<name>/cursor-bridge/`,
//! holding the session registry, model preferences and the default project. The hub hands out
//! **one shared `CursorBridgeService` per workspace** (the registry is file-level read-modify-
//! write, so every writer in the process must share the same lock) and remembers which workspace
//! `init` bound last so callers that carry no workspace context still land somewhere sensible.
//!
//! The pre-0.12.10 global folder (`~/.cc-panes/cursor-bridge/`) is kept read-only as a fallback
//! for resume-id binding and for the "current workspace" pointer file.

use crate::services::cursor_bridge_service::CursorBridgeService;
use crate::utils::error::{AppError, AppResult};
use crate::utils::AppPaths;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use tracing::debug;

const CURRENT_FILE: &str = "current-v1.json";
const REGISTRY_SUBDIR: &str = "cursor-bridge";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct CurrentWorkspace {
    schema_version: u32,
    workspace_name: String,
}

pub struct CursorBridgeHub {
    app_paths: Arc<AppPaths>,
    services: Mutex<HashMap<String, Arc<CursorBridgeService>>>,
    legacy: Arc<CursorBridgeService>,
}

impl CursorBridgeHub {
    pub fn new(app_paths: Arc<AppPaths>) -> Self {
        let legacy = Arc::new(CursorBridgeService::open(app_paths.cursor_bridge_dir()));
        Self {
            app_paths,
            services: Mutex::new(HashMap::new()),
            legacy,
        }
    }

    /// Registry folder for a workspace.
    pub fn registry_dir(&self, workspace_name: &str) -> PathBuf {
        self.app_paths
            .workspace_dir(workspace_name.trim())
            .join(REGISTRY_SUBDIR)
    }

    /// The single shared service for a workspace's registry.
    pub fn for_workspace(&self, workspace_name: &str) -> AppResult<Arc<CursorBridgeService>> {
        let name = validate_workspace_name(workspace_name)?;
        let mut services = self.services.lock();
        if let Some(existing) = services.get(&name) {
            return Ok(existing.clone());
        }
        let service = Arc::new(CursorBridgeService::open(self.registry_dir(&name)));
        services.insert(name, service.clone());
        Ok(service)
    }

    /// The pre-workspace global registry. Read-only fallback; new sessions never go here.
    pub fn legacy(&self) -> Arc<CursorBridgeService> {
        self.legacy.clone()
    }

    /// Workspace bound by the most recent `init`, if any.
    pub fn current_workspace(&self) -> Option<String> {
        let path = self.current_file();
        let raw = std::fs::read_to_string(path).ok()?;
        let current: CurrentWorkspace = serde_json::from_str(&raw).ok()?;
        let name = current.workspace_name.trim();
        (!name.is_empty()).then(|| name.to_string())
    }

    pub fn set_current_workspace(&self, workspace_name: &str) -> AppResult<()> {
        let name = validate_workspace_name(workspace_name)?;
        let payload = CurrentWorkspace {
            schema_version: 1,
            workspace_name: name,
        };
        let json = serde_json::to_string_pretty(&payload)
            .map_err(|error| AppError::from(format!("serialize current workspace: {error}")))?;
        crate::utils::atomic_file::write_atomic(&self.current_file(), json)
            .map_err(|error| AppError::from(format!("write current workspace: {error}")))?;
        Ok(())
    }

    /// Workspaces that currently have a registry on disk (plus the legacy folder if present).
    pub fn registries_on_disk(&self) -> Vec<Arc<CursorBridgeService>> {
        let mut out = Vec::new();
        if let Ok(entries) = std::fs::read_dir(self.app_paths.workspaces_dir()) {
            for entry in entries.filter_map(|entry| entry.ok()) {
                let dir = entry.path();
                if !dir.join(REGISTRY_SUBDIR).is_dir() {
                    continue;
                }
                let Some(name) = dir.file_name().and_then(|value| value.to_str()) else {
                    continue;
                };
                if let Ok(service) = self.for_workspace(name) {
                    out.push(service);
                }
            }
        }
        if self.app_paths.cursor_bridge_dir().is_dir() {
            out.push(self.legacy.clone());
        }
        out
    }

    /// `cursor-chat-scan` found the chat id for a launch: bind it wherever that launch's session
    /// lives. Returns the workspace-agnostic session snapshot when one matched.
    pub fn bind_resume_chat_id(
        &self,
        launch_id: &str,
        resume_chat_id: &str,
    ) -> AppResult<Option<crate::models::cursor_bridge::CursorBridgeSession>> {
        for service in self.registries_on_disk() {
            if let Some(session) = service.bind_resume_chat_id(launch_id, resume_chat_id)? {
                debug!(launch_id, "cursor-bridge: resume chat id bound");
                return Ok(Some(session));
            }
        }
        Ok(None)
    }

    fn current_file(&self) -> PathBuf {
        self.app_paths.cursor_bridge_dir().join(CURRENT_FILE)
    }
}

fn validate_workspace_name(name: &str) -> AppResult<String> {
    let trimmed = name.trim();
    if trimmed.is_empty() || trimmed.contains(['/', '\\']) || trimmed.contains("..") {
        return Err(AppError::from(format!("Invalid workspace name '{}'", name)));
    }
    Ok(trimmed.to_string())
}

#[cfg(test)]
#[path = "cursor_bridge_hub_tests.rs"]
mod tests;
