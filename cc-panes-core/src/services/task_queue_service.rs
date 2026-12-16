use crate::models::task_queue::{
    PermissionDecisionStatus, TaskQueueControlPatch, TaskQueueItemDraft, TaskQueueSnapshot,
};
use crate::repository::TaskQueueRepository;
use crate::services::{AutomaticWriteAuthority, TerminalBackend};
use crate::utils::error::{AppError, AppResult};
use cc_cli_adapters::{ClaudeAdapter, CliToolAdapter};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

#[path = "task_queue_service/images.rs"]
mod images;
pub use images::{TASK_QUEUE_IMAGE_RETENTION, TASK_QUEUE_IMAGE_STORAGE_MAX_BYTES};

pub const TASK_QUEUE_IMAGE_MAX_BYTES: u64 = 20 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnattendedPermissionDecision {
    AllowNew,
    AllowExisting,
    NoDecision,
}

pub struct TaskQueueService {
    repository: Arc<TaskQueueRepository>,
    image_root: PathBuf,
    trusted_source_root: PathBuf,
    image_lock: Mutex<()>,
}

impl TaskQueueService {
    pub fn new(
        repository: Arc<TaskQueueRepository>,
        image_root: PathBuf,
        trusted_source_root: PathBuf,
    ) -> Self {
        Self {
            repository,
            image_root,
            trusted_source_root,
            image_lock: Mutex::new(()),
        }
    }

    pub fn repository(&self) -> &Arc<TaskQueueRepository> {
        &self.repository
    }

    pub fn snapshot(&self, session_id: &str) -> AppResult<TaskQueueSnapshot> {
        self.repository.snapshot(session_id)
    }

    pub fn set_global_enabled(&self, enabled: bool, now: i64) -> AppResult<()> {
        self.repository.set_global_enabled(enabled, now)?;
        Ok(())
    }

    pub fn authorize_unattended_permission_request(
        &self,
        session_id: &str,
        cli_tool: &str,
        payload: &serde_json::Value,
        backend: &dyn TerminalBackend,
        now: i64,
    ) -> AppResult<UnattendedPermissionDecision> {
        if cli_tool != "claude" {
            return Ok(UnattendedPermissionDecision::NoDecision);
        }
        let request = match ClaudeAdapter::new().validate_permission_request(payload) {
            Ok(request) if request.tool_name != "AskUserQuestion" => request,
            _ => return Ok(UnattendedPermissionDecision::NoDecision),
        };
        let Some(status) = backend.get_session_status(session_id)? else {
            return Ok(UnattendedPermissionDecision::NoDecision);
        };
        if status.status.is_terminal()
            || matches!(
                backend.automatic_write_authority(session_id)?,
                AutomaticWriteAuthority::Unavailable
            )
        {
            return Ok(UnattendedPermissionDecision::NoDecision);
        }

        let fingerprint = permission_request_fingerprint(&request)?;
        let Some(record) = self.repository.record_permission_decision_if_eligible(
            session_id,
            &request.tool_use_id,
            &fingerprint,
            now,
        )?
        else {
            return Ok(UnattendedPermissionDecision::NoDecision);
        };
        Ok(match record.status {
            PermissionDecisionStatus::Inserted if record.decision.as_deref() == Some("allow") => {
                UnattendedPermissionDecision::AllowNew
            }
            PermissionDecisionStatus::Existing if record.decision.as_deref() == Some("allow") => {
                UnattendedPermissionDecision::AllowExisting
            }
            _ => UnattendedPermissionDecision::NoDecision,
        })
    }

    pub fn add_item(
        &self,
        session_id: &str,
        draft: &TaskQueueItemDraft,
        now: i64,
    ) -> AppResult<TaskQueueSnapshot> {
        let _guard = self
            .image_lock
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let draft = draft.validated()?;
        let mut unique_refs = HashSet::new();
        for image_ref in &draft.image_refs {
            if !unique_refs.insert(image_ref.as_str()) {
                return Err(AppError::coded(
                    "IMAGE_REF_INVALID",
                    "A staged image may appear only once in a task",
                ));
            }
            self.resolve_image_ref(session_id, image_ref)?;
        }
        self.repository.add_item(session_id, &draft, now)
    }

    pub fn delete_item(
        &self,
        session_id: &str,
        item_id: &str,
        now: i64,
    ) -> AppResult<TaskQueueSnapshot> {
        // A delivery-unknown item may already be in use by the CLI. Cancellation only
        // removes the queue reference; session exit or retention cleanup releases files.
        self.repository.delete_item(session_id, item_id, now)
    }

    pub fn clear_queue(&self, session_id: &str, now: i64) -> AppResult<TaskQueueSnapshot> {
        self.repository.clear_queue(session_id, now)
    }

    pub fn update_control(
        &self,
        session_id: &str,
        patch: &TaskQueueControlPatch,
        now: i64,
    ) -> AppResult<TaskQueueSnapshot> {
        self.repository.update_control(session_id, patch, now)
    }

    pub fn retry_item(
        &self,
        session_id: &str,
        item_id: &str,
        now: i64,
    ) -> AppResult<TaskQueueSnapshot> {
        self.repository.retry_item(session_id, item_id, now)
    }

    pub fn complete_claim(
        &self,
        session_id: &str,
        item_id: &str,
        token: &str,
        now: i64,
    ) -> AppResult<bool> {
        // PTY submission acknowledges bytes, not attachment consumption. Keep the
        // image lease established by effective_prompt until session exit or expiry.
        self.repository
            .complete_claim(session_id, item_id, token, now)
    }
}

fn permission_request_fingerprint(
    request: &cc_cli_adapters::StructuredPermissionRequest,
) -> AppResult<String> {
    let bytes = serde_json::to_vec(request).map_err(|error| {
        AppError::from(format!("Failed to fingerprint permission request: {error}"))
    })?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}

#[cfg(test)]
#[path = "task_queue_service_unattended_responder_tests.rs"]
mod unattended_responder_tests;
