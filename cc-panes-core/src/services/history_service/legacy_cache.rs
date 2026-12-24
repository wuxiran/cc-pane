//! Explicit removal of a project's legacy in-project caches (`<project>/.ccpanes/.cache`).

use super::{equivalent_path_key, HistoryService};
use crate::utils::normalize_project_path;
use crate::utils::project_dirs::{self, LegacyCacheCleanup};
use anyhow::{ensure, Result};
use std::path::Path;

impl HistoryService {
    /// Delete `<project>/.ccpanes/.cache` (minus the entries that must stay in the project),
    /// for an explicit user action. The open history repository first stops reading the legacy
    /// database so the files are not held open (Windows) while they are deleted.
    pub fn cleanup_legacy_project_cache(&self, project_path: &Path) -> Result<LegacyCacheCleanup> {
        ensure!(
            project_path.is_absolute() && project_path.is_dir(),
            "HISTORY_LOCAL_PATH_REQUIRED: legacy cache cleanup requires an existing absolute host directory"
        );
        let project_path = normalize_project_path(project_path);
        project_dirs::check_cache_dirs(&project_path)?;
        let repo = {
            let repos = self.repos.lock().unwrap_or_else(|e| e.into_inner());
            equivalent_path_key(&repos, &project_path).and_then(|key| repos.get(&key).cloned())
        };
        if let Some(repo) = repo {
            let _files = repo.lock_files();
            repo.detach_legacy()?;
        }
        Ok(project_dirs::cleanup_legacy_project_cache(&project_path)?)
    }
}

#[cfg(test)]
#[path = "legacy_cache_tests.rs"]
mod tests;
