use super::{resolve_base_commit, WorktreeService};
use crate::utils::{output_with_timeout, GIT_LOCAL_TIMEOUT};
use std::path::Path;
use std::process::Command;

impl WorktreeService {
    /// New-session launches preserve the selected project directory inside a repository.
    /// Check the pinned tree before creation, so a missing project cannot silently open
    /// the repository root or leave a worktree that the launch cannot use.
    pub fn prepare_session_worktree(
        &self,
        cwd: &str,
        name: &str,
        branch: &str,
        base_ref: Option<&str>,
    ) -> Result<String, String> {
        let repo = dunce::canonicalize(self.repo_root(cwd)?)
            .map_err(|error| format!("Failed to resolve repository directory: {error}"))?;
        let source = dunce::canonicalize(cwd)
            .map_err(|error| format!("Failed to resolve session directory: {error}"))?;
        if !source.is_dir() {
            return Err("Session working directory must be a directory".into());
        }
        let relative = source
            .strip_prefix(&repo)
            .map_err(|_| "Session working directory is outside the repository".to_string())?;
        let commit = resolve_base_commit(&repo, base_ref.unwrap_or("HEAD"))?;
        ensure_project_in_commit(&repo, &commit, relative)?;
        let target = self.add_worktree_from_ref(cwd, name, Some(branch), Some(&commit))?;
        let target = dunce::canonicalize(target)
            .map_err(|error| format!("Failed to resolve created worktree: {error}"))?;
        let launch_cwd = dunce::canonicalize(target.join(relative)).map_err(|error| {
            format!("Project directory is unavailable in the created worktree: {error}")
        })?;
        if !launch_cwd.is_dir() || !launch_cwd.starts_with(&target) {
            return Err("Project directory is outside the created worktree".into());
        }
        Ok(launch_cwd.to_string_lossy().into_owned())
    }
}

fn ensure_project_in_commit(repo: &Path, commit: &str, relative: &Path) -> Result<(), String> {
    if relative.as_os_str().is_empty() {
        return Ok(());
    }
    let path = relative
        .components()
        .map(|part| {
            part.as_os_str()
                .to_str()
                .ok_or("Project path is not valid UTF-8")
        })
        .collect::<Result<Vec<_>, _>>()?
        .join("/");
    let object = format!("{commit}:{path}");
    let output = output_with_timeout(
        Command::new("git")
            .args(["cat-file", "-t", &object])
            .current_dir(repo),
        GIT_LOCAL_TIMEOUT,
    )
    .map_err(|error| format!("Failed to check project in selected base: {error}"))?;
    if !output.status.success() || String::from_utf8_lossy(&output.stdout).trim() != "tree" {
        return Err(format!("Project directory '{path}' does not exist in the selected base commit; choose a base that contains this project"));
    }
    Ok(())
}

#[cfg(test)]
#[path = "session_launch_tests.rs"]
mod tests;
