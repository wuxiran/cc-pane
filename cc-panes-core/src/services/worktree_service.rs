mod chat_fork;
mod session_launch;
mod wsl_fork;

use crate::services::GitService;
use crate::utils::{
    output_with_timeout, paths_equivalent, GIT_CHECKOUT_TIMEOUT, GIT_LOCAL_TIMEOUT,
};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::Command;

/// Worktree 信息
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeInfo {
    pub path: String,
    pub branch: String,
    pub commit: String,
    pub is_main: bool,
}

/// Worktree 服务 - 管理 Git Worktree
pub struct WorktreeService;

impl WorktreeService {
    pub fn new() -> Self {
        Self
    }

    /// 检查项目是否为 Git 仓库
    pub fn is_git_repo(&self, project_path: &str) -> bool {
        GitService::discover_repo_root(Path::new(project_path)).is_ok()
    }

    /// 列出所有 worktree
    pub fn list_worktrees(&self, project_path: &str) -> Result<Vec<WorktreeInfo>, String> {
        let repo_root = self.repo_root(project_path)?;

        let output = output_with_timeout(
            Command::new("git")
                .args(["worktree", "list", "--porcelain"])
                .current_dir(&repo_root),
            GIT_LOCAL_TIMEOUT,
        )
        .map_err(|e| format!("Failed to execute git command: {}", e))?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(format!("git worktree list failed: {}", stderr));
        }

        let stdout = String::from_utf8_lossy(&output.stdout);
        // `git worktree list` always emits the primary worktree first. The discovered
        // repo root is the current linked worktree when this method is called from one,
        // so it cannot be used to decide which entry owns the repository.
        let main_path = stdout
            .lines()
            .find_map(|line| line.strip_prefix("worktree "))
            .map(str::to_owned)
            .unwrap_or_else(|| repo_root.to_string_lossy().into_owned());
        self.parse_worktree_list(&stdout, &main_path)
    }

    /// 解析 worktree 列表输出
    fn parse_worktree_list(
        &self,
        output: &str,
        main_path: &str,
    ) -> Result<Vec<WorktreeInfo>, String> {
        let mut worktrees = Vec::new();
        let mut current_path = String::new();
        let mut current_commit = String::new();
        let mut current_branch = String::new();

        for line in output.lines() {
            if line.starts_with("worktree ") {
                current_path = line.strip_prefix("worktree ").unwrap_or("").to_string();
            } else if line.starts_with("HEAD ") {
                current_commit = line.strip_prefix("HEAD ").unwrap_or("").to_string();
            } else if line.starts_with("branch ") {
                current_branch = line
                    .strip_prefix("branch refs/heads/")
                    .unwrap_or(line.strip_prefix("branch ").unwrap_or(""))
                    .to_string();
            } else if line.is_empty() && !current_path.is_empty() {
                let is_main = paths_equivalent(&current_path, main_path);
                worktrees.push(WorktreeInfo {
                    path: current_path.clone(),
                    branch: current_branch.clone(),
                    commit: current_commit.chars().take(7).collect(),
                    is_main,
                });
                current_path.clear();
                current_commit.clear();
                current_branch.clear();
            }
        }

        if !current_path.is_empty() {
            let is_main = paths_equivalent(&current_path, main_path);
            worktrees.push(WorktreeInfo {
                path: current_path,
                branch: current_branch,
                commit: current_commit.chars().take(7).collect(),
                is_main,
            });
        }

        Ok(worktrees)
    }

    /// 添加新的 worktree
    pub fn add_worktree(
        &self,
        project_path: &str,
        name: &str,
        branch: Option<&str>,
    ) -> Result<String, String> {
        self.add_worktree_from_ref(project_path, name, branch, None)
    }

    /// Create from a pinned commit without switching or modifying the source checkout.
    pub fn add_worktree_from_ref(
        &self,
        project_path: &str,
        name: &str,
        branch: Option<&str>,
        base_ref: Option<&str>,
    ) -> Result<String, String> {
        // 验证 worktree 名称安全性
        crate::utils::validate_worktree_name(name).map_err(|e| e.to_string())?;

        let project_dir = self.repo_root(project_path)?;
        let base_commit = base_ref
            .map(|reference| resolve_base_commit(&project_dir, reference))
            .transpose()?;
        let parent_dir = project_dir
            .parent()
            .ok_or("Failed to get parent directory")?;

        let project_name = project_dir
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or("Failed to get project name")?;

        // 分组目录模式: {repo}-worktrees/{name}/
        let worktrees_dir = parent_dir.join(format!("{}-worktrees", project_name));
        if std::fs::symlink_metadata(&worktrees_dir)
            .map(|metadata| metadata.file_type().is_symlink())
            .unwrap_or(false)
        {
            return Err("Worktree container must not be a symlink".to_string());
        }
        if !worktrees_dir.exists() {
            std::fs::create_dir_all(&worktrees_dir)
                .map_err(|e| format!("Failed to create worktrees directory: {}", e))?;
        }
        let canonical_parent = dunce::canonicalize(parent_dir)
            .map_err(|error| format!("Failed to validate worktree parent: {error}"))?;
        let canonical_container = dunce::canonicalize(&worktrees_dir)
            .map_err(|error| format!("Failed to validate worktree container: {error}"))?;
        if canonical_container.parent() != Some(canonical_parent.as_path()) {
            return Err("Worktree container escapes repository parent".to_string());
        }
        let worktree_path = worktrees_dir.join(name);
        if std::fs::symlink_metadata(&worktree_path).is_ok() {
            return Err("Worktree destination already exists".to_string());
        }

        let worktree_path_str = worktree_path.to_string_lossy().to_string();

        let mut args = vec!["worktree".to_string(), "add".to_string()];

        if let Some(b) = branch {
            if b.is_empty() || b.starts_with('-') {
                return Err("Invalid worktree branch name".to_string());
            }
            args.push("-b".to_string());
            args.push(b.to_string());
        }

        args.push("--".to_string());
        args.push(worktree_path_str.clone());
        if let Some(commit) = base_commit {
            args.push(commit);
        }

        let output = output_with_timeout(
            Command::new("git")
                .args(&args)
                .current_dir(&project_dir)
                .env("GIT_LFS_SKIP_SMUDGE", "1"),
            GIT_CHECKOUT_TIMEOUT,
        )
        .map_err(|e| format!("Failed to execute git command: {}", e))?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(format!("Failed to create worktree: {}", stderr));
        }

        Ok(worktree_path_str)
    }

    /// 删除 worktree
    pub fn remove_worktree(&self, project_path: &str, worktree_path: &str) -> Result<(), String> {
        let repo_root = self.repo_root(project_path)?;
        let registered = self
            .list_worktrees(repo_root.to_string_lossy().as_ref())?
            .into_iter()
            .find(|worktree| !worktree.is_main && paths_equivalent(&worktree.path, worktree_path))
            .ok_or_else(|| "Worktree path is not a registered non-main worktree".to_string())?;
        if std::fs::symlink_metadata(&registered.path)
            .map(|metadata| metadata.file_type().is_symlink())
            .unwrap_or(false)
        {
            return Err("Worktree path must not be a symlink".to_string());
        }

        let output = output_with_timeout(
            Command::new("git")
                .args(["worktree", "remove", "--force", "--", &registered.path])
                .current_dir(&repo_root),
            GIT_LOCAL_TIMEOUT,
        )
        .map_err(|e| format!("Failed to execute git command: {}", e))?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(format!("Failed to remove worktree: {}", stderr));
        }

        Ok(())
    }

    fn repo_root(&self, project_path: &str) -> Result<PathBuf, String> {
        GitService::discover_repo_root(Path::new(project_path))
            .map_err(|_| "Not a Git repository".to_string())
    }
}

fn resolve_base_commit(repo: &Path, reference: &str) -> Result<String, String> {
    if reference.trim().is_empty() || reference.starts_with('-') {
        return Err("Invalid worktree base reference".to_string());
    }
    let output = output_with_timeout(
        Command::new("git")
            .args([
                "rev-parse",
                "--verify",
                "--end-of-options",
                &format!("{reference}^{{commit}}"),
            ])
            .current_dir(repo),
        GIT_LOCAL_TIMEOUT,
    )
    .map_err(|error| format!("Failed to resolve worktree base reference: {error}"))?;
    let commit = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if !output.status.success()
        || !matches!(commit.len(), 40 | 64)
        || !commit
            .chars()
            .all(|character| character.is_ascii_hexdigit())
    {
        return Err("Worktree base reference must resolve to a commit".to_string());
    }
    Ok(commit)
}

impl Default for WorktreeService {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
#[path = "worktree_service_tests.rs"]
mod tests;
