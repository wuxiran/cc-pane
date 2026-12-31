use crate::repository::{HistoryRepository, LaunchRecord, SessionStartedUpsertResult};
use crate::services::cli_sessions::last_prompt::{is_app_message, truncate_prompt};
use std::collections::HashMap;
use std::sync::Arc;

const MAX_MODEL_ID_CHARS: usize = 256;

fn validate_model_id(model_id: Option<&str>) -> Result<(), String> {
    if model_id.is_some_and(|value| {
        value.chars().count() > MAX_MODEL_ID_CHARS
            || value.chars().any(|character| character.is_control())
    }) {
        return Err(format!(
            "launch history model id must be at most {MAX_MODEL_ID_CHARS} characters and contain no control characters"
        ));
    }
    Ok(())
}

/// 启动历史 Service - 封装对 HistoryRepository 的操作
pub struct LaunchHistoryService {
    repo: Arc<HistoryRepository>,
}

pub struct CreatedLaunchHistory<'a> {
    pub launch_id: &'a str,
    pub project_name: &'a str,
    pub project_path: &'a str,
    pub pty_session_id: &'a str,
    pub cli_tool: &'a str,
    pub runtime_kind: &'a str,
    pub wsl_distro: Option<&'a str>,
    pub workspace_name: Option<&'a str>,
    pub workspace_path: Option<&'a str>,
    pub launch_cwd: Option<&'a str>,
    pub provider_id: Option<&'a str>,
    /// 实际用的供应商账号：优先后端解析结果，拿不到时用请求里点名的账号。
    pub provider_account_id: Option<&'a str>,
    pub model_id: Option<&'a str>,
    pub provider_selection: Option<&'a str>,
    pub launch_profile_id: Option<&'a str>,
    pub workspace_snapshot_id: Option<&'a str>,
}

impl LaunchHistoryService {
    pub fn new(repo: Arc<HistoryRepository>) -> Self {
        Self { repo }
    }

    /// 启动时冻结的配置指纹；旧记录或旧库没有时为 `None`。
    pub fn launch_snapshot(&self, launch: &str) -> Result<Option<serde_json::Value>, String> {
        self.repo.launch_snapshot(launch)
    }

    /// 添加启动记录，返回记录 ID
    #[allow(clippy::too_many_arguments)]
    pub fn add(
        &self,
        project_id: &str,
        project_name: &str,
        project_path: &str,
        cli_tool: &str,
        runtime_kind: &str,
        wsl_distro: Option<&str>,
        workspace_name: Option<&str>,
        workspace_path: Option<&str>,
        launch_cwd: Option<&str>,
        provider_id: Option<&str>,
        provider_account_id: Option<&str>,
        model_id: Option<&str>,
        provider_selection: Option<&str>,
        launch_profile_id: Option<&str>,
        workspace_snapshot_id: Option<&str>,
    ) -> Result<i64, String> {
        validate_model_id(model_id)?;
        self.repo.add(
            project_id,
            project_name,
            project_path,
            cli_tool,
            runtime_kind,
            wsl_distro,
            workspace_name,
            workspace_path,
            launch_cwd,
            provider_id,
            provider_account_id,
            model_id,
            provider_selection,
            launch_profile_id,
            workspace_snapshot_id,
        )
    }

    /// 获取最近的启动记录
    pub fn list(&self, limit: usize) -> Result<Vec<LaunchRecord>, String> {
        self.repo.list(limit)
    }

    /// 同 `add`，但在写入时就把 `pty_session_id` 设上。
    /// 用于 MCP `launch_task` 由后端直接创建 PTY 的路径，避免 hook 上报前
    /// `find_by_launch_id` 拿到 `pty_session_id = NULL` 的竞态。
    #[allow(clippy::too_many_arguments)]
    pub fn add_with_pty_session(
        &self,
        project_id: &str,
        project_name: &str,
        project_path: &str,
        pty_session_id: &str,
        cli_tool: &str,
        runtime_kind: &str,
        wsl_distro: Option<&str>,
        workspace_name: Option<&str>,
        workspace_path: Option<&str>,
        launch_cwd: Option<&str>,
        provider_id: Option<&str>,
        provider_account_id: Option<&str>,
        model_id: Option<&str>,
        provider_selection: Option<&str>,
        launch_profile_id: Option<&str>,
        workspace_snapshot_id: Option<&str>,
    ) -> Result<i64, String> {
        validate_model_id(model_id)?;
        self.repo.add_with_pty_session(
            project_id,
            project_name,
            project_path,
            pty_session_id,
            cli_tool,
            runtime_kind,
            wsl_distro,
            workspace_name,
            workspace_path,
            launch_cwd,
            provider_id,
            provider_account_id,
            model_id,
            provider_selection,
            launch_profile_id,
            workspace_snapshot_id,
        )
    }

    /// 按项目路径获取启动记录（SQL 层路径规范化过滤）
    pub fn list_by_project(
        &self,
        project_path: &str,
        limit: usize,
    ) -> Result<Vec<LaunchRecord>, String> {
        self.repo.list_by_project(project_path, limit)
    }

    /// 更新 Claude Session ID
    pub fn update_session_id(&self, id: i64, resume_session_id: &str) -> Result<(), String> {
        self.repo.update_session_id(id, resume_session_id)
    }

    /// 标记 resume id 的来源（issued / osc-title / backfill / rescue / manual）
    pub fn update_resume_source(&self, id: i64, source: &str) -> Result<(), String> {
        self.repo.update_resume_source(id, source)
    }

    /// 按 pty_session_id 写入 resume id 及来源（OSC 标题捕获等确定性通道）
    pub fn update_resume_session_with_source_by_pty(
        &self,
        pty_session_id: &str,
        resume_session_id: &str,
        source: &str,
    ) -> Result<Option<i64>, String> {
        self.repo
            .update_resume_session_with_source_by_pty(pty_session_id, resume_session_id, source)
            .map(|result| result.map(|selected| selected.record_id))
    }

    /// Source-aware PTY binding that also returns the value retained by transaction arbitration.
    pub fn update_resume_session_with_source_by_pty_with_result(
        &self,
        pty_session_id: &str,
        resume_session_id: &str,
        source: &str,
    ) -> Result<Option<SessionStartedUpsertResult>, String> {
        self.repo.update_resume_session_with_source_by_pty(
            pty_session_id,
            resume_session_id,
            source,
        )
    }

    pub fn bind_pty_session(
        &self,
        launch_id: &str,
        pty_session_id: &str,
        cli_tool: &str,
        model_id: Option<&str>,
        provider_id: Option<&str>,
        provider_account_id: Option<&str>,
    ) -> Result<Option<i64>, String> {
        validate_model_id(model_id)?;
        self.repo.bind_pty_session(
            launch_id,
            pty_session_id,
            cli_tool,
            model_id,
            provider_id,
            provider_account_id,
        )
    }

    pub fn bind_or_add_created_session(
        &self,
        record: CreatedLaunchHistory<'_>,
    ) -> Result<i64, String> {
        if let Some(id) = self.bind_pty_session(
            record.launch_id,
            record.pty_session_id,
            record.cli_tool,
            record.model_id,
            record.provider_id,
            record.provider_account_id,
        )? {
            return Ok(id);
        }

        self.add_with_pty_session(
            record.launch_id,
            record.project_name,
            record.project_path,
            record.pty_session_id,
            record.cli_tool,
            record.runtime_kind,
            record.wsl_distro,
            record.workspace_name,
            record.workspace_path,
            record.launch_cwd,
            record.provider_id,
            record.provider_account_id,
            record.model_id,
            record.provider_selection,
            record.launch_profile_id,
            record.workspace_snapshot_id,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn update_session_started(
        &self,
        launch_id: &str,
        pty_session_id: &str,
        resume_session_id: &str,
        cli_tool: &str,
        runtime_kind: &str,
        wsl_distro: Option<&str>,
        launch_cwd: Option<&str>,
    ) -> Result<Option<i64>, String> {
        self.repo.update_session_started(
            launch_id,
            pty_session_id,
            resume_session_id,
            cli_tool,
            runtime_kind,
            wsl_distro,
            launch_cwd,
        )
    }

    /// 同 [`Self::update_session_started`]，但返回落库后的 resume id / 来源（hook 的 resume id
    /// 可能因来源优先级被拒，例如用户手动指定过）。
    #[allow(clippy::too_many_arguments)]
    pub fn update_session_started_with_result(
        &self,
        launch_id: &str,
        pty_session_id: &str,
        resume_session_id: &str,
        cli_tool: &str,
        runtime_kind: &str,
        wsl_distro: Option<&str>,
        launch_cwd: Option<&str>,
    ) -> Result<Option<SessionStartedUpsertResult>, String> {
        self.repo.update_session_started_with_result(
            launch_id,
            pty_session_id,
            resume_session_id,
            cli_tool,
            runtime_kind,
            wsl_distro,
            launch_cwd,
        )
    }

    /// CAS invalidate the current Claude identity for one PTY after `/clear`.
    /// A stale clear is a no-op when SessionStart has already installed a new id.
    pub fn clear_session_identity_by_pty_if_matches(
        &self,
        pty_session_id: &str,
        old_resume_session_id: &str,
    ) -> Result<Option<i64>, String> {
        self.repo
            .clear_session_identity_by_pty_if_matches(pty_session_id, old_resume_session_id)
    }

    /// 按 PTY 补写 wsl_distro（只填空值，见 repo 同名方法）。
    pub fn fill_wsl_distro_by_pty_if_null(
        &self,
        pty_session_id: &str,
        wsl_distro: &str,
    ) -> Result<Option<i64>, String> {
        self.repo
            .fill_wsl_distro_by_pty_if_null(pty_session_id, wsl_distro)
    }

    /// 把一次启动记成 failed，并给预发的 resume id 写墓碑（见 repo 同名方法）。
    pub fn mark_launch_failed_by_pty(
        &self,
        pty_session_id: &str,
        failure_reason: &str,
        issued_resume_session_id: Option<&str>,
    ) -> Result<Option<i64>, String> {
        self.repo.mark_launch_failed_by_pty(
            pty_session_id,
            failure_reason,
            issued_resume_session_id,
        )
    }

    /// 回填会话启动信息（upsert）：有记录则更新，无记录则创建带 pty+resume 的完整记录。
    /// 用于 GUI 经 TabBar 新建等不写 launch_history 的启动路径，使 Codex 也能 reload 恢复。
    #[allow(clippy::too_many_arguments)]
    pub fn upsert_session_started(
        &self,
        launch_id: &str,
        pty_session_id: &str,
        resume_session_id: &str,
        cli_tool: &str,
        runtime_kind: &str,
        wsl_distro: Option<&str>,
        launch_cwd: Option<&str>,
        project_path: &str,
        project_name: &str,
        workspace_path: Option<&str>,
    ) -> Result<i64, String> {
        self.repo.upsert_session_started(
            launch_id,
            pty_session_id,
            resume_session_id,
            cli_tool,
            runtime_kind,
            wsl_distro,
            launch_cwd,
            project_path,
            project_name,
            workspace_path,
        )
    }

    /// Source-aware upsert. The repository arbitrates source priority and CLI ownership
    /// in the same transaction that binds the PTY and writes the resume id.
    #[allow(clippy::too_many_arguments)]
    pub fn upsert_session_started_with_source(
        &self,
        launch_id: &str,
        pty_session_id: &str,
        resume_session_id: &str,
        cli_tool: &str,
        runtime_kind: &str,
        wsl_distro: Option<&str>,
        launch_cwd: Option<&str>,
        project_path: &str,
        project_name: &str,
        workspace_path: Option<&str>,
        resume_source: &str,
    ) -> Result<SessionStartedUpsertResult, String> {
        self.repo.upsert_session_started_with_source(
            launch_id,
            pty_session_id,
            resume_session_id,
            cli_tool,
            runtime_kind,
            wsl_distro,
            launch_cwd,
            project_path,
            project_name,
            workspace_path,
            resume_source,
        )
    }

    /// 更新最后 Prompt
    pub fn update_last_prompt(&self, id: i64, last_prompt: &str) -> Result<(), String> {
        self.repo.update_last_prompt(id, last_prompt)
    }

    pub fn update_last_prompt_by_pty_session_id(
        &self,
        pty_session_id: &str,
        last_prompt: &str,
    ) -> Result<Option<i64>, String> {
        // worker 上报等由 CC-Panes 代发的消息不覆盖用户最后说的话。
        if is_app_message(last_prompt) {
            return Ok(None);
        }
        self.repo
            .update_last_prompt_by_pty_session_id(pty_session_id, last_prompt)
    }

    /// 一批会话各自「用户最后说的话」，一次查完；没有记录的不在表里。
    pub fn last_prompts_by_pty_session_ids(
        &self,
        pty_session_ids: &[String],
    ) -> Result<HashMap<String, String>, String> {
        let rows = self.repo.last_prompts_by_pty_session_ids(pty_session_ids)?;
        Ok(rows
            .into_iter()
            // 旧版本可能已经把代发的消息存进来了。
            .filter(|(_, prompt)| !prompt.trim().is_empty() && !is_app_message(prompt))
            .map(|(id, prompt)| (id, truncate_prompt(prompt.trim())))
            .collect())
    }

    /// 更新已有会话记录的时间戳，返回记录 ID（不存在则返回 None）
    pub fn touch_by_session_id(&self, resume_session_id: &str) -> Result<Option<i64>, String> {
        self.repo.touch_by_session_id(resume_session_id)
    }

    pub fn find_by_pty_session_id(
        &self,
        pty_session_id: &str,
    ) -> Result<Option<crate::repository::LaunchRecord>, String> {
        self.repo.find_by_pty_session_id(pty_session_id)
    }

    pub fn find_by_resume_session_id(
        &self,
        resume_session_id: &str,
    ) -> Result<Option<crate::repository::LaunchRecord>, String> {
        self.repo.find_by_resume_session_id(resume_session_id)
    }

    /// 续接一个对话时该沿用的运行配置：最近一次**带着配置**启动它的那份。
    /// 中间可能夹着没带配置、因此没续上的记录，不能只看最新一条。
    pub fn launch_profile_for_resume(
        &self,
        cli_tool: &str,
        resume_session_id: &str,
    ) -> Result<Option<String>, String> {
        Ok(self
            .list_by_resume_session_id(resume_session_id, 100)?
            .into_iter()
            .filter(|record| record.cli_tool == cli_tool)
            .filter_map(|record| record.launch_profile_id)
            .find(|profile| !profile.trim().is_empty()))
    }

    pub fn list_by_resume_session_id(
        &self,
        resume_session_id: &str,
        limit: usize,
    ) -> Result<Vec<crate::repository::LaunchRecord>, String> {
        self.repo
            .list_by_resume_session_id(resume_session_id, limit)
    }

    pub fn find_by_launch_id(
        &self,
        launch_id: &str,
    ) -> Result<Option<crate::repository::LaunchRecord>, String> {
        self.repo.find_by_launch_id(launch_id)
    }

    /// 删除单条启动记录
    pub fn delete(&self, id: i64) -> Result<(), String> {
        self.repo.delete_by_id(id)
    }

    /// 清空启动记录
    pub fn clear(&self) -> Result<(), String> {
        self.repo.clear()
    }
}

#[cfg(test)]
#[path = "launch_history_service_tests.rs"]
mod tests;
