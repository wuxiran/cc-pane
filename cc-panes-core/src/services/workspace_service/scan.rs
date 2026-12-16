//! 扫描目录，发现 Git 仓库及其 worktree。

use super::WorkspaceService;
use crate::models::{ScannedRepo, ScannedWorktree};
use crate::utils::{output_with_timeout, GIT_LOCAL_TIMEOUT};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

impl WorkspaceService {
    /// 扫描指定目录，发现 Git 仓库及其 worktree，按主仓库分组返回
    pub fn scan_directory(root: &Path) -> Result<Vec<ScannedRepo>, String> {
        if !root.is_dir() {
            return Err(format!(
                "Path does not exist or is not a directory: {}",
                root.display()
            ));
        }

        let entries = fs::read_dir(root).map_err(|e| format!("Failed to read directory: {}", e))?;

        // 收集所有子目录的 git 信息
        // key = 主仓库路径, value = ScannedRepo
        let mut repo_map: HashMap<String, ScannedRepo> = HashMap::new();

        for entry in entries.filter_map(|e| e.ok()) {
            let sub_dir = entry.path();
            if !sub_dir.is_dir() {
                continue;
            }

            let git_path = sub_dir.join(".git");
            if !git_path.exists() {
                continue;
            }

            if git_path.is_dir() {
                Self::collect_main_repo(&mut repo_map, &sub_dir);
            } else if git_path.is_file() {
                Self::collect_worktree(&mut repo_map, &sub_dir);
            }
        }

        let mut result: Vec<ScannedRepo> = repo_map.into_values().collect();
        result.sort_by_key(|repo| repo.main_path.clone());
        Ok(result)
    }

    /// 普通 Git 仓库
    fn collect_main_repo(repo_map: &mut HashMap<String, ScannedRepo>, sub_dir: &Path) {
        let main_path = sub_dir.to_string_lossy().to_string();
        let main_branch = Self::read_branch_from_dir(sub_dir);

        // 获取该仓库的 worktree 列表
        let worktrees = Self::get_worktrees_for_repo(sub_dir);

        let entry = repo_map
            .entry(main_path.clone())
            .or_insert_with(|| ScannedRepo {
                main_path,
                main_branch,
                worktrees: Vec::new(),
            });
        // 合并 worktree（避免重复）
        for wt in worktrees {
            if !entry.worktrees.iter().any(|w| w.path == wt.path) {
                entry.worktrees.push(wt);
            }
        }
    }

    /// Worktree：.git 是文件，找到主仓库
    fn collect_worktree(repo_map: &mut HashMap<String, ScannedRepo>, sub_dir: &Path) {
        if let Some((main_repo_path, wt_branch)) = Self::resolve_worktree_main(sub_dir) {
            let wt_path = sub_dir.to_string_lossy().to_string();
            let main_branch = Self::read_branch_from_dir(&PathBuf::from(&main_repo_path));

            let entry = repo_map
                .entry(main_repo_path.clone())
                .or_insert_with(|| ScannedRepo {
                    main_path: main_repo_path,
                    main_branch,
                    worktrees: Vec::new(),
                });
            if !entry.worktrees.iter().any(|w| w.path == wt_path) {
                entry.worktrees.push(ScannedWorktree {
                    path: wt_path,
                    branch: wt_branch,
                });
            }
        }
    }

    /// 读取目录的当前分支名
    fn read_branch_from_dir(dir: &Path) -> String {
        let git_path = dir.join(".git");
        let head_path = if git_path.is_file() {
            // Worktree
            if let Ok(content) = fs::read_to_string(&git_path) {
                let gitdir = content.trim_start_matches("gitdir:").trim();
                let gitdir_path = if Path::new(gitdir).is_absolute() {
                    PathBuf::from(gitdir)
                } else {
                    dir.join(gitdir)
                };
                gitdir_path.join("HEAD")
            } else {
                return String::new();
            }
        } else if git_path.is_dir() {
            git_path.join("HEAD")
        } else {
            return String::new();
        };

        if let Ok(content) = fs::read_to_string(&head_path) {
            if content.starts_with("ref: refs/heads/") {
                content
                    .trim_start_matches("ref: refs/heads/")
                    .trim()
                    .to_string()
            } else {
                "HEAD".to_string()
            }
        } else {
            String::new()
        }
    }

    /// 使用 git worktree list --porcelain 获取仓库的所有 worktree
    fn get_worktrees_for_repo(repo_path: &Path) -> Vec<ScannedWorktree> {
        let output = output_with_timeout(
            Command::new("git")
                .args(["worktree", "list", "--porcelain"])
                .current_dir(repo_path),
            GIT_LOCAL_TIMEOUT,
        );

        let output = match output {
            Ok(o) if o.status.success() => o,
            _ => return Vec::new(),
        };

        let stdout = String::from_utf8_lossy(&output.stdout);
        let repo_path_str = repo_path.to_string_lossy().to_string();
        let mut worktrees = Vec::new();
        let mut current_path = String::new();
        let mut current_branch = String::new();

        for line in stdout.lines() {
            if line.starts_with("worktree ") {
                current_path = line.strip_prefix("worktree ").unwrap_or("").to_string();
            } else if line.starts_with("branch ") {
                current_branch = line
                    .strip_prefix("branch refs/heads/")
                    .unwrap_or(line.strip_prefix("branch ").unwrap_or(""))
                    .to_string();
            } else if line.is_empty() && !current_path.is_empty() {
                // 跳过主仓库自身
                if current_path != repo_path_str {
                    worktrees.push(ScannedWorktree {
                        path: current_path.clone(),
                        branch: current_branch.clone(),
                    });
                }
                current_path.clear();
                current_branch.clear();
            }
        }

        // 处理最后一条（porcelain 输出末尾可能没有空行）
        if !current_path.is_empty() && current_path != repo_path_str {
            worktrees.push(ScannedWorktree {
                path: current_path,
                branch: current_branch,
            });
        }

        worktrees
    }

    /// 从 worktree 的 .git 文件解析出主仓库路径和当前分支
    fn resolve_worktree_main(wt_dir: &Path) -> Option<(String, String)> {
        let git_file = wt_dir.join(".git");
        let content = fs::read_to_string(&git_file).ok()?;
        let gitdir = content.trim_start_matches("gitdir:").trim();
        let gitdir_path = if Path::new(gitdir).is_absolute() {
            PathBuf::from(gitdir)
        } else {
            wt_dir.join(gitdir)
        };

        // gitdir_path = .git/worktrees/<name>
        // 向上两层得到 .git/，再取 parent 得到主仓库根目录
        let worktrees_dir = gitdir_path.parent()?; // .git/worktrees/
        let git_dir = worktrees_dir.parent()?; // .git/
        let main_repo = git_dir.parent()?; // 主仓库根目录

        let branch = Self::read_branch_from_dir(wt_dir);
        Some((main_repo.to_string_lossy().to_string(), branch))
    }
}
