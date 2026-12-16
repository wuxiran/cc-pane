//! 迁移时的目录复制与复制后校验。

use super::migration_paths;
use super::WorkspaceService;
use crate::models::Workspace;
use std::collections::HashMap;
use std::fs;
use std::path::Path;

const MIGRATION_EXCLUDED_NAMES: &[&str] = &[
    "node_modules",
    "target",
    ".venv",
    ".next",
    "dist",
    "build",
    ".turbo",
    ".cache",
    "__pycache__",
];

const MIGRATION_PROJECT_LIST_RELATIVE_PATHS: &[&str] =
    &[".ccpanes/projects.yaml", ".ccpanes/projects.csv"];

#[derive(Debug, Default, Clone, Copy)]
pub(super) struct CopyStats {
    pub(super) files: u64,
    pub(super) bytes: u64,
}

impl WorkspaceService {
    pub(super) fn verify_workspace_metadata(
        &self,
        source_root: &Path,
        target_root: &Path,
    ) -> Result<(), String> {
        if !target_root.exists() {
            return Err(format!(
                "Migration verification failed because target root is missing: {}",
                target_root.display()
            ));
        }

        let source_claude = source_root.join("CLAUDE.md");
        if source_claude.exists() && !target_root.join("CLAUDE.md").exists() {
            return Err(
                "Migration verification failed because CLAUDE.md was not copied".to_string(),
            );
        }

        Ok(())
    }

    pub(super) fn verify_directory_copy(&self, source: &Path, target: &Path) -> Result<(), String> {
        let source_manifest = self.build_manifest(source)?;
        let target_manifest = self.build_manifest(target)?;
        for (relative_path, source_size) in source_manifest {
            match target_manifest.get(&relative_path) {
                Some(target_size) if *target_size == source_size => {}
                _ => {
                    return Err(format!(
                        "Migration verification failed for '{}' at '{}'",
                        source.display(),
                        relative_path
                    ));
                }
            }
        }
        Ok(())
    }

    fn build_manifest(&self, root: &Path) -> Result<HashMap<String, u64>, String> {
        let mut manifest = HashMap::new();
        self.collect_manifest(root, root, &mut manifest)?;
        Ok(manifest)
    }

    fn collect_manifest(
        &self,
        base: &Path,
        current: &Path,
        manifest: &mut HashMap<String, u64>,
    ) -> Result<(), String> {
        let entries = fs::read_dir(current)
            .map_err(|e| format!("Failed to read directory '{}': {}", current.display(), e))?;

        for entry in entries {
            let entry = entry.map_err(|e| format!("Failed to read directory entry: {}", e))?;
            let path = entry.path();
            let relative = path
                .strip_prefix(base)
                .map_err(|e| format!("Failed to calculate relative path: {}", e))?;
            let relative_string = Self::normalize_relative_path(&relative.to_string_lossy());
            if self.should_skip_migration_entry(relative) {
                continue;
            }
            let metadata = fs::symlink_metadata(&path)
                .map_err(|e| format!("Failed to read metadata '{}': {}", path.display(), e))?;
            if metadata.file_type().is_symlink() {
                continue;
            }
            if metadata.is_dir() {
                self.collect_manifest(base, &path, manifest)?;
            } else if metadata.is_file() {
                manifest.insert(relative_string, metadata.len());
            }
        }

        Ok(())
    }

    pub(super) fn copy_directory_recursive(
        &self,
        source: &Path,
        destination: &Path,
    ) -> Result<CopyStats, String> {
        migration_paths::ensure_separate_target(source, destination)?;
        self.ensure_directory_exists(destination)?;
        migration_paths::ensure_separate_target(source, destination)?;
        let mut stats = CopyStats::default();
        self.copy_directory_recursive_inner(source, source, destination, &mut stats)?;
        Ok(stats)
    }

    pub(super) fn copy_workspace_shell(
        &self,
        workspace: &Workspace,
        source_root: &Path,
        destination_root: &Path,
    ) -> Result<CopyStats, String> {
        let source_root_text = source_root.to_string_lossy().to_string();
        let skipped_project_roots: Vec<String> = workspace
            .projects
            .iter()
            .filter(|project| {
                project.ssh.is_none()
                    && Self::relative_path_from_workspace(&project.path, &source_root_text)
                        .is_some()
            })
            .map(|project| Self::normalize_compare_path(&project.path))
            .collect();

        migration_paths::ensure_separate_target(source_root, destination_root)?;
        self.ensure_directory_exists(destination_root)?;
        migration_paths::ensure_separate_target(source_root, destination_root)?;
        let mut stats = CopyStats::default();
        self.copy_directory_recursive_filtered(
            source_root,
            source_root,
            destination_root,
            &skipped_project_roots,
            &mut stats,
        )?;
        Ok(stats)
    }

    fn copy_directory_recursive_inner(
        &self,
        source_root: &Path,
        source: &Path,
        destination: &Path,
        stats: &mut CopyStats,
    ) -> Result<(), String> {
        let entries = fs::read_dir(source).map_err(|e| {
            format!(
                "Failed to read source directory '{}': {}",
                source.display(),
                e
            )
        })?;

        for entry in entries {
            let entry = entry.map_err(|e| format!("Failed to read source entry: {}", e))?;
            let source_path = entry.path();
            let relative = source_path
                .strip_prefix(source_root)
                .map_err(|e| format!("Failed to calculate relative path: {}", e))?;
            if self.should_skip_migration_entry(relative) {
                continue;
            }

            let metadata = fs::symlink_metadata(&source_path).map_err(|e| {
                format!("Failed to read metadata '{}': {}", source_path.display(), e)
            })?;
            let destination_path = destination.join(entry.file_name());

            if metadata.file_type().is_symlink() {
                if fs::metadata(&source_path)
                    .map(|resolved| resolved.is_file())
                    .unwrap_or(false)
                {
                    let copied = fs::copy(&source_path, &destination_path).map_err(|e| {
                        format!(
                            "Failed to copy symlinked file '{}' to '{}': {}",
                            source_path.display(),
                            destination_path.display(),
                            e
                        )
                    })?;
                    stats.files += 1;
                    stats.bytes += copied;
                }
                continue;
            }

            if metadata.is_dir() {
                self.ensure_directory_exists(&destination_path)?;
                self.copy_directory_recursive_inner(
                    source_root,
                    &source_path,
                    &destination_path,
                    stats,
                )?;
            } else if metadata.is_file() {
                let copied = fs::copy(&source_path, &destination_path).map_err(|e| {
                    format!(
                        "Failed to copy file '{}' to '{}': {}",
                        source_path.display(),
                        destination_path.display(),
                        e
                    )
                })?;
                stats.files += 1;
                stats.bytes += copied;
            }
        }

        Ok(())
    }

    fn copy_directory_recursive_filtered(
        &self,
        source_root: &Path,
        source: &Path,
        destination: &Path,
        skipped_project_roots: &[String],
        stats: &mut CopyStats,
    ) -> Result<(), String> {
        let entries = fs::read_dir(source).map_err(|e| {
            format!(
                "Failed to read source directory '{}': {}",
                source.display(),
                e
            )
        })?;

        for entry in entries {
            let entry = entry.map_err(|e| format!("Failed to read source entry: {}", e))?;
            let source_path = entry.path();
            let relative = source_path
                .strip_prefix(source_root)
                .map_err(|e| format!("Failed to calculate relative path: {}", e))?;
            if self.should_skip_workspace_shell_entry(relative, &source_path, skipped_project_roots)
            {
                continue;
            }

            let metadata = fs::symlink_metadata(&source_path).map_err(|e| {
                format!("Failed to read metadata '{}': {}", source_path.display(), e)
            })?;
            let destination_path = destination.join(entry.file_name());

            if metadata.file_type().is_symlink() {
                if fs::metadata(&source_path)
                    .map(|resolved| resolved.is_file())
                    .unwrap_or(false)
                {
                    let copied = fs::copy(&source_path, &destination_path).map_err(|e| {
                        format!(
                            "Failed to copy symlinked file '{}' to '{}': {}",
                            source_path.display(),
                            destination_path.display(),
                            e
                        )
                    })?;
                    stats.files += 1;
                    stats.bytes += copied;
                }
                continue;
            }

            if metadata.is_dir() {
                self.ensure_directory_exists(&destination_path)?;
                self.copy_directory_recursive_filtered(
                    source_root,
                    &source_path,
                    &destination_path,
                    skipped_project_roots,
                    stats,
                )?;
            } else if metadata.is_file() {
                let copied = fs::copy(&source_path, &destination_path).map_err(|e| {
                    format!(
                        "Failed to copy file '{}' to '{}': {}",
                        source_path.display(),
                        destination_path.display(),
                        e
                    )
                })?;
                stats.files += 1;
                stats.bytes += copied;
            }
        }

        Ok(())
    }

    pub(super) fn should_skip_migration_entry(&self, relative: &Path) -> bool {
        let normalized = Self::normalize_relative_path(&relative.to_string_lossy());
        if MIGRATION_PROJECT_LIST_RELATIVE_PATHS.contains(&normalized.as_str()) {
            return true;
        }
        relative.components().any(|component| {
            let component = component.as_os_str().to_string_lossy();
            MIGRATION_EXCLUDED_NAMES
                .iter()
                .any(|excluded| *excluded == component)
        })
    }

    pub(super) fn should_skip_workspace_shell_entry(
        &self,
        relative: &Path,
        source_path: &Path,
        skipped_project_roots: &[String],
    ) -> bool {
        if self.should_skip_migration_entry(relative) {
            return true;
        }

        // 跳过根由 normalize_compare_path（跨形式身份键）生成，源路径也必须用同一口径，
        // 否则 `/mnt/d/...` 源与 `D:\...` 注册的项目会对不上。身份键只折叠盘符部分的
        // ASCII 大小写，WSL Linux 路径保持大小写（与 #77 的要求一致）。
        let normalized_source = Self::normalize_compare_path(&source_path.to_string_lossy());
        skipped_project_roots.iter().any(|project_root| {
            normalized_source == *project_root
                || normalized_source
                    .starts_with(&(project_root.trim_end_matches('/').to_string() + "/"))
        })
    }

    pub(super) fn ensure_directory_exists(&self, path: &Path) -> Result<(), String> {
        fs::create_dir_all(path)
            .map_err(|e| format!("Failed to create directory '{}': {}", path.display(), e))
    }
}
