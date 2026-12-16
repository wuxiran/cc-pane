//! 工作空间根目录下的引导文件：CLAUDE.md 与 `.ccpanes/projects.yaml`。

use super::super::workspace_projects_manifest as projects_manifest;
use super::WorkspaceService;
use crate::models::Workspace;
use crate::utils::{output_with_timeout, GIT_LOCAL_TIMEOUT};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const LEGACY_PROJECTS_CSV_MARKER: &str = "`.ccpanes/projects.csv`";
const PROJECTS_MANIFEST_MARKER: &str = "`.ccpanes/projects.yaml`";

impl WorkspaceService {
    pub(super) fn ensure_workspace_files_at_path(
        &self,
        workspace: &Workspace,
        target_root: &Path,
    ) -> Result<(), String> {
        let ccpanes_dir = target_root.join(".ccpanes");
        fs::create_dir_all(&ccpanes_dir)
            .map_err(|e| format!("Failed to create target .ccpanes directory: {}", e))?;
        self.write_projects_manifest_for_root(target_root, workspace)?;

        let claude_md_path = target_root.join("CLAUDE.md");
        if !claude_md_path.exists() {
            let content = format!(
                "# {}\n\n> CC-Panes 管理的工作空间\n\n## 子项目\n项目列表见 `.ccpanes/projects.yaml`（按机器分段，只看本机主机名那一段）。\n",
                workspace.name
            );
            fs::write(&claude_md_path, content)
                .map_err(|e| format!("Failed to write target CLAUDE.md: {}", e))?;
        }

        Ok(())
    }

    pub(super) fn write_projects_manifest_for_root(
        &self,
        root_path: &Path,
        workspace: &Workspace,
    ) -> Result<(), String> {
        let ccpanes_dir = root_path.join(".ccpanes");
        fs::create_dir_all(&ccpanes_dir)
            .map_err(|e| format!("Failed to create .ccpanes directory: {}", e))?;
        let local_projects = workspace
            .projects
            .iter()
            .map(|project| projects_manifest::ManifestProject {
                path: project.path.clone(),
                alias: project.alias.clone().unwrap_or_default(),
                branch: Self::get_git_branch_for_manifest(&project.path),
                status: Self::get_git_status_for_manifest(&project.path).to_string(),
            })
            .collect();
        // 工作空间目录可能被多台机器同步共用：只替换本机那一段，保留其他机器的段。
        let mut manifest = projects_manifest::load(&ccpanes_dir);
        projects_manifest::replace_machine(
            &mut manifest,
            &projects_manifest::current_machine_label(),
            local_projects,
        );
        projects_manifest::save(&ccpanes_dir, &manifest)?;
        Self::point_claude_md_at_manifest(root_path);
        Ok(())
    }

    /// 旧版生成的 CLAUDE.md 写的是「项目列表见 `.ccpanes/projects.csv`」，csv 删除后改指向 yaml。
    /// 只替换这一个生成出来的路径记号，不动用户写的其他内容。
    fn point_claude_md_at_manifest(root_path: &Path) {
        let claude_md = root_path.join("CLAUDE.md");
        let Ok(content) = fs::read_to_string(&claude_md) else {
            return;
        };
        if content.contains(LEGACY_PROJECTS_CSV_MARKER) {
            let _ = fs::write(
                &claude_md,
                content.replace(LEGACY_PROJECTS_CSV_MARKER, PROJECTS_MANIFEST_MARKER),
            );
        }
    }

    /// 在工作空间 path 下生成引导文件（CLAUDE.md + .ccpanes/projects.yaml）
    pub(super) fn init_workspace_files(&self, ws: &Workspace) -> Result<(), String> {
        let ws_path = match &ws.path {
            Some(p) => PathBuf::from(p),
            None => return Ok(()),
        };

        // 创建 .ccpanes/ 目录
        let ccpanes_dir = ws_path.join(".ccpanes");
        fs::create_dir_all(&ccpanes_dir).map_err(|e| {
            format!(
                "Failed to create .ccpanes directory in workspace path: {}",
                e
            )
        })?;

        // 生成 CLAUDE.md（仅当不存在时）
        let claude_md_path = ws_path.join("CLAUDE.md");
        if !claude_md_path.exists() {
            let content = format!(
                "# {}\n\n> CC-Panes 管理的工作空间\n\n## 子项目\n\n项目列表见 `.ccpanes/projects.yaml`（按机器分段，只看本机主机名那一段）。\n",
                ws.name
            );
            fs::write(&claude_md_path, content)
                .map_err(|e| format!("Failed to write CLAUDE.md: {}", e))?;
        }

        // 生成初始 projects.yaml
        self.write_projects_manifest_for_root(&ws_path, ws)?;

        Ok(())
    }

    /// 同步 projects.yaml 到工作空间 path 下的 .ccpanes/ 目录
    pub(super) fn sync_projects_manifest(&self, ws: &Workspace) {
        let ws_path = match &ws.path {
            Some(p) => PathBuf::from(p),
            None => return,
        };
        let _ = self.write_projects_manifest_for_root(&ws_path, ws);
    }

    /// 获取 git 当前分支名（用于项目清单）
    fn get_git_branch_for_manifest(path: &str) -> String {
        let output = output_with_timeout(
            Command::new("git")
                .args(["branch", "--show-current"])
                .current_dir(path),
            GIT_LOCAL_TIMEOUT,
        );
        match output {
            Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout).trim().to_string(),
            _ => String::new(),
        }
    }

    /// 获取 git 工作区状态（用于项目清单）
    fn get_git_status_for_manifest(path: &str) -> &'static str {
        let output = output_with_timeout(
            Command::new("git")
                .args(["status", "--porcelain"])
                .current_dir(path),
            GIT_LOCAL_TIMEOUT,
        );
        match output {
            Ok(o) if o.status.success() => {
                if String::from_utf8_lossy(&o.stdout).trim().is_empty() {
                    "clean"
                } else {
                    "dirty"
                }
            }
            _ => "unknown",
        }
    }
}
