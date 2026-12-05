//! 插件写文件（`fs` 权限，apiVersion 2）：只能往「授权根目录」里铺文件。
//!
//! 授权根目录只有两种来源，都由后端记录（不信前端传来的路径）：
//! 1. 用户在插件弹出的原生对话框里选的文件夹（`plugin_files_pick { directory: true }`）；
//! 2. 插件通过 `plugin_workspace_create` 新建的工作空间目录。
//!
//! 授权只在本次运行内有效，停用 / 卸载插件时清掉。写入**从不覆盖**已有文件（create_new），
//! 不跟随符号链接，文件数和总大小有上限——够铺一个模板目录（如资料空间），不够当通用文件系统用。

use super::{safe_relative, validate_id, PluginService};
use crate::utils::{AppError, AppResult};
use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Component, Path, PathBuf};

pub const MAX_TREE_FILES: usize = 200;
pub const MAX_TREE_BYTES: usize = 10 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginTreeFile {
    /// 相对目标目录的路径，只允许普通路径段（`a/b.md`）。
    pub path: String,
    pub content: String,
    /// Unix 上设成 0755（脚本用）。
    #[serde(default)]
    pub executable: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginTreeReport {
    pub root: String,
    /// 本次新写的文件（相对路径）。
    pub written: Vec<String>,
    /// 已存在、保留原样的文件。
    pub kept: Vec<String>,
}

/// `~/x` 展开成主目录下的路径；其余原样。必须是绝对路径、不含 `..`。
pub fn resolve_user_path(raw: &str) -> AppResult<PathBuf> {
    let trimmed = raw.trim();
    let path = if trimmed == "~" || trimmed.starts_with("~/") || trimmed.starts_with("~\\") {
        let home = dirs::home_dir().ok_or_else(|| AppError::from("找不到主目录"))?;
        let rest = trimmed[1..].trim_start_matches(['/', '\\']);
        if rest.is_empty() {
            home
        } else {
            home.join(rest)
        }
    } else {
        PathBuf::from(trimmed)
    };
    if !path.is_absolute() {
        return Err(AppError::from(format!(
            "路径「{raw}」必须是绝对路径或 ~/ 开头"
        )));
    }
    if path.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err(AppError::from(format!("路径「{raw}」不能包含 ..")));
    }
    Ok(path)
}

/// 从 `root` 往下到 `path` 的每一段，凡已存在的都不能是符号链接。
fn ensure_no_symlink(root: &Path, path: &Path) -> AppResult<()> {
    let mut current = root.to_path_buf();
    let check = |p: &Path| -> AppResult<()> {
        match fs::symlink_metadata(p) {
            Ok(meta) if meta.file_type().is_symlink() => Err(AppError::from(format!(
                "{} 是符号链接，拒绝写入",
                p.display()
            ))),
            _ => Ok(()),
        }
    };
    check(&current)?;
    if let Ok(rest) = path.strip_prefix(root) {
        for component in rest.components() {
            current.push(component);
            check(&current)?;
        }
    }
    Ok(())
}

impl PluginService {
    /// 记一个授权根目录（后端在对话框选中 / 新建工作空间后调用）。
    pub fn grant_root(&self, id: &str, root: &Path) -> AppResult<()> {
        validate_id(id)?;
        if !root.is_absolute() || root.components().any(|c| matches!(c, Component::ParentDir)) {
            return Err(AppError::from("授权目录必须是不含 .. 的绝对路径"));
        }
        let mut grants = self.grants.lock();
        let list = grants.entry(id.to_string()).or_default();
        if !list.iter().any(|existing| existing == root) {
            list.push(root.to_path_buf());
        }
        Ok(())
    }

    pub fn clear_grants(&self, id: &str) {
        self.grants.lock().remove(id);
    }

    /// `target` 落在哪个授权根目录下（含根目录本身）。
    fn granted_root_for(&self, id: &str, target: &Path) -> AppResult<PathBuf> {
        self.grants
            .lock()
            .get(id)
            .and_then(|roots| roots.iter().find(|root| target.starts_with(root)).cloned())
            .ok_or_else(|| {
                AppError::from(format!(
                    "插件 {id} 只能写入用户选择的文件夹或它新建的工作空间目录：{}",
                    target.display()
                ))
            })
    }

    /// 往授权目录里铺一棵文件树：先建 `dirs`，再逐个 create_new 写文件，已存在的保留。
    pub fn write_tree(
        &self,
        id: &str,
        target: &str,
        files: &[PluginTreeFile],
        dirs: &[String],
    ) -> AppResult<PluginTreeReport> {
        let target = resolve_user_path(target)?;
        let root = self.granted_root_for(id, &target)?;
        self.write_tree_unchecked(&root, &target, files, dirs)
    }

    /// 插件新建工作空间时用：把 `path` 记为授权根目录，并（在登记工作空间之前）铺好文件树。
    /// 先铺模板再登记，工作空间初始化时就不会抢先写通用的 CLAUDE.md。
    pub fn prepare_workspace_root(
        &self,
        id: &str,
        path: &Path,
        files: &[PluginTreeFile],
        dirs: &[String],
    ) -> AppResult<PluginTreeReport> {
        self.grant_root(id, path)?;
        self.write_tree_unchecked(path, path, files, dirs)
    }

    fn write_tree_unchecked(
        &self,
        root: &Path,
        target: &Path,
        files: &[PluginTreeFile],
        dirs: &[String],
    ) -> AppResult<PluginTreeReport> {
        if files.len() > MAX_TREE_FILES {
            return Err(AppError::from(format!(
                "一次最多写 {MAX_TREE_FILES} 个文件"
            )));
        }
        let total: usize = files.iter().map(|f| f.content.len()).sum();
        if total > MAX_TREE_BYTES {
            return Err(AppError::from(format!(
                "文件总大小超过 {} MB",
                MAX_TREE_BYTES / 1024 / 1024
            )));
        }
        // 先全部校验再动手，免得写一半才发现坏路径
        let rel_files: Vec<PathBuf> = files
            .iter()
            .map(|f| safe_relative(&f.path))
            .collect::<AppResult<_>>()?;
        let rel_dirs: Vec<PathBuf> = dirs
            .iter()
            .map(|d| safe_relative(d))
            .collect::<AppResult<_>>()?;

        ensure_no_symlink(root, target)?;
        fs::create_dir_all(target)?;
        for dir in &rel_dirs {
            let path = target.join(dir);
            ensure_no_symlink(root, &path)?;
            fs::create_dir_all(&path)?;
        }
        let mut written = Vec::new();
        let mut kept = Vec::new();
        for (file, rel) in files.iter().zip(&rel_files) {
            let path = target.join(rel);
            if let Some(parent) = path.parent() {
                ensure_no_symlink(root, parent)?;
                fs::create_dir_all(parent)?;
            }
            ensure_no_symlink(root, &path)?;
            match OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(mut handle) => {
                    handle.write_all(file.content.as_bytes())?;
                    if file.executable {
                        mark_executable(&path)?;
                    }
                    written.push(file.path.clone());
                }
                Err(err) if err.kind() == ErrorKind::AlreadyExists => kept.push(file.path.clone()),
                Err(err) => return Err(err.into()),
            }
        }
        Ok(PluginTreeReport {
            root: target.to_string_lossy().to_string(),
            written,
            kept,
        })
    }
}

#[cfg(unix)]
fn mark_executable(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(0o755))
}

#[cfg(not(unix))]
fn mark_executable(_path: &Path) -> std::io::Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn svc(tmp: &TempDir) -> PluginService {
        PluginService::new(
            tmp.path().join("plugins"),
            None,
            tmp.path().join("plugin-data"),
        )
    }

    fn file(path: &str, content: &str) -> PluginTreeFile {
        PluginTreeFile {
            path: path.into(),
            content: content.into(),
            executable: false,
        }
    }

    #[test]
    fn writes_only_inside_granted_roots_and_never_overwrites() {
        let tmp = TempDir::new().unwrap();
        let svc = svc(&tmp);
        let lib = tmp.path().join("lib");
        let target = lib.to_string_lossy().to_string();
        let files = [
            file("CLAUDE.md", "template"),
            file(".claude/skills/a/SKILL.md", "a"),
        ];

        // 没授权
        assert!(svc.write_tree("lib-space", &target, &files, &[]).is_err());
        svc.grant_root("lib-space", &lib).unwrap();
        // 别的插件的授权不算
        assert!(svc.write_tree("other", &target, &files, &[]).is_err());

        fs::create_dir_all(&lib).unwrap();
        fs::write(lib.join("CLAUDE.md"), "mine").unwrap();
        let report = svc
            .write_tree(
                "lib-space",
                &target,
                &files,
                &["inbox".into(), "works".into()],
            )
            .unwrap();
        assert_eq!(report.written, vec![".claude/skills/a/SKILL.md"]);
        assert_eq!(report.kept, vec!["CLAUDE.md"]);
        assert_eq!(fs::read_to_string(lib.join("CLAUDE.md")).unwrap(), "mine");
        assert!(lib.join("inbox").is_dir());

        // 子目录也算在授权里；父目录、兄弟目录不算
        let sub = lib.join("works").to_string_lossy().to_string();
        assert!(svc
            .write_tree("lib-space", &sub, &[file("x.md", "x")], &[])
            .is_ok());
        let parent = tmp.path().to_string_lossy().to_string();
        assert!(svc.write_tree("lib-space", &parent, &files, &[]).is_err());
        let sibling = tmp.path().join("libx").to_string_lossy().to_string();
        assert!(svc.write_tree("lib-space", &sibling, &files, &[]).is_err());

        // 坏路径、..、绝对路径
        assert!(svc
            .write_tree("lib-space", &target, &[file("../x", "")], &[])
            .is_err());
        assert!(svc
            .write_tree("lib-space", &target, &[file("/etc/x", "")], &[])
            .is_err());
        let dotdot = format!("{target}/../escape");
        assert!(svc.write_tree("lib-space", &dotdot, &files, &[]).is_err());

        svc.clear_grants("lib-space");
        assert!(svc.write_tree("lib-space", &target, &files, &[]).is_err());
    }

    #[test]
    fn limits_and_symlinks_are_enforced() {
        let tmp = TempDir::new().unwrap();
        let svc = svc(&tmp);
        let lib = tmp.path().join("lib");
        fs::create_dir_all(&lib).unwrap();
        svc.grant_root("p", &lib).unwrap();
        let target = lib.to_string_lossy().to_string();
        let many: Vec<_> = (0..=MAX_TREE_FILES)
            .map(|i| file(&format!("f{i}"), ""))
            .collect();
        assert!(svc.write_tree("p", &target, &many, &[]).is_err());
        let big = [file("big", &"x".repeat(MAX_TREE_BYTES + 1))];
        assert!(svc.write_tree("p", &target, &big, &[]).is_err());
        #[cfg(unix)]
        {
            let outside = tmp.path().join("outside");
            fs::create_dir_all(&outside).unwrap();
            std::os::unix::fs::symlink(&outside, lib.join("link")).unwrap();
            assert!(svc
                .write_tree("p", &target, &[file("link/evil.md", "x")], &[])
                .is_err());
            assert!(!outside.join("evil.md").exists());

            let script = PluginTreeFile {
                path: "run.sh".into(),
                content: "#!/bin/sh".into(),
                executable: true,
            };
            svc.write_tree("p", &target, &[script], &[]).unwrap();
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(lib.join("run.sh"))
                .unwrap()
                .permissions()
                .mode();
            assert_ne!(mode & 0o111, 0);
        }
    }

    #[test]
    fn user_paths_expand_home_and_reject_relative() {
        let home = dirs::home_dir().unwrap();
        assert_eq!(
            resolve_user_path("~/CC-Panes-Library").unwrap(),
            home.join("CC-Panes-Library")
        );
        assert!(resolve_user_path("relative/x").is_err());
        assert!(resolve_user_path("/a/../b").is_err());
    }
}
