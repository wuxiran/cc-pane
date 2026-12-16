//! WSL 启动的项目信任：trust key 推导、脏 key 清扫、预写

use super::CodexAdapter;
#[cfg(any(windows, test))]
use anyhow::{Context, Result};
#[cfg(any(windows, test))]
use std::fs;
use std::path::Path;
#[cfg(windows)]
use std::path::PathBuf;
#[cfg(any(windows, test))]
use toml_edit::{DocumentMut, Item};
#[cfg(windows)]
use tracing::info;
#[cfg(any(windows, test))]
use tracing::warn;

impl CodexAdapter {
    #[cfg(any(windows, test))]
    fn posix_parent(path: &str) -> Option<&str> {
        let path = path.trim_end_matches('/');
        let index = path.rfind('/')?;
        Some(if index == 0 { "/" } else { &path[..index] })
    }

    #[cfg(any(windows, test))]
    fn posix_file_name(path: &str) -> Option<&str> {
        path.trim_end_matches('/').rsplit('/').next()
    }

    #[cfg(any(windows, test))]
    fn wsl_main_repo_trust_key(project_path: &str, dot_git_content: &str) -> Option<String> {
        let git_dir = dot_git_content.trim().strip_prefix("gitdir:")?.trim();
        if git_dir.is_empty() {
            return None;
        }

        // Windows 侧 git 写的 gitdir 是盘符路径（`D:/repo/.git/worktrees/x`）。旧实现把它当
        // 相对路径拼到 cwd 后面，产出 `/mnt/d/wt/D:/repo` 这种脏 key；先转成 WSL 视角。
        let resolved = if git_dir.starts_with('/') {
            git_dir.to_string()
        } else if let Some(posix) =
            cc_panes_paths::to_wsl_posix(git_dir, cc_panes_paths::DEFAULT_WSL_MOUNT_ROOT)
        {
            posix
        } else {
            format!("{}/{git_dir}", project_path.trim_end_matches('/'))
        };
        let worktrees_dir = Self::posix_parent(&resolved)?;
        if Self::posix_file_name(worktrees_dir) != Some("worktrees") {
            return None;
        }
        let common_dir = Self::posix_parent(worktrees_dir)?;
        if Self::posix_file_name(common_dir) != Some(".git") {
            return None;
        }
        Self::posix_parent(common_dir).map(str::to_string)
    }

    #[cfg(any(windows, test))]
    fn wsl_project_trust_keys(project_path: &str, dot_git_content: Option<&str>) -> Vec<String> {
        let project_path = if project_path.len() > 1 {
            project_path.trim_end_matches('/')
        } else {
            project_path
        };
        if project_path.is_empty() {
            return Vec::new();
        }

        let mut keys = vec![project_path.to_string()];
        if let Some(main_repo) = dot_git_content
            .and_then(|content| Self::wsl_main_repo_trust_key(project_path, content))
            .filter(|key| key != project_path)
        {
            keys.push(main_repo);
        }
        keys.retain(|key| {
            let dirty = Self::is_dirty_wsl_trust_key(key);
            if dirty {
                warn!(
                    trust_key = %key,
                    "codex(wsl): refusing to write malformed project trust key"
                );
            }
            !dirty
        });
        keys
    }

    /// WSL trust key 的脏形态护栏：路径里夹着盘符（`/x/D:/y`），或挂载盘套挂载盘
    /// （`/mnt/c/mnt/d`）。这些都是把 Windows 路径当相对路径拼接的产物，codex 永远不会
    /// 以它们为 cwd，写进去只会污染用户的 config.toml。
    #[cfg(any(windows, test))]
    fn is_dirty_wsl_trust_key(key: &str) -> bool {
        let bytes = key.as_bytes();
        let embedded_drive = bytes.windows(4).any(|window| {
            window[0] == b'/'
                && window[1].is_ascii_alphabetic()
                && window[2] == b':'
                && window[3] == b'/'
        }) || (bytes.len() >= 3
            && bytes[bytes.len() - 3] == b'/'
            && bytes[bytes.len() - 2].is_ascii_alphabetic()
            && bytes[bytes.len() - 1] == b':');
        let nested_mount = cc_panes_paths::mnt_drive_letter(key).is_some()
            && key
                .get("/mnt/x".len()..)
                .is_some_and(|rest| cc_panes_paths::mnt_drive_letter(rest).is_some());
        embedded_drive || nested_mount
    }

    /// 一次性清扫旧版本写进 WSL config.toml 的脏 trust key。
    ///
    /// 只删带 [`CCPANES_TRUST_MARKER`] 的条目（确属 CC-Panes 写入）；没有标记的只 warn，
    /// 由用户自己决定。删除前把原文件备份到同目录 `config.toml.bak-<unix 秒>`。
    /// 返回删除的条目数；没有可删的条目时不写文件。
    #[cfg(any(windows, test))]
    fn cleanup_dirty_wsl_trust_keys_at(path: &Path) -> Result<usize> {
        if !path.is_file() {
            return Ok(0);
        }
        let content = fs::read_to_string(path)
            .with_context(|| format!("failed to read Codex config {}", path.display()))?;
        let mut document = content
            .parse::<DocumentMut>()
            .with_context(|| format!("failed to parse Codex config {}", path.display()))?;
        let Some(projects) = document
            .get_mut("projects")
            .and_then(Item::as_table_like_mut)
        else {
            return Ok(0);
        };

        let dirty_keys = projects
            .iter()
            .map(|(key, _)| key.to_string())
            .filter(|key| Self::is_dirty_wsl_trust_key(key))
            .collect::<Vec<_>>();
        let mut removed = 0;
        for key in dirty_keys {
            let marked = projects
                .get(&key)
                .and_then(Item::as_table_like)
                .and_then(|project| project.get("trust_level"))
                .is_some_and(Self::is_ccpanes_marked_item);
            if !marked {
                warn!(
                    config = %path.display(),
                    trust_key = %key,
                    "codex(wsl): malformed project trust key is not managed by cc-panes; leaving it"
                );
                continue;
            }
            let Some(project) = projects.get_mut(&key).and_then(Item::as_table_like_mut) else {
                continue;
            };
            project.remove("trust_level");
            if project.is_empty() {
                projects.remove(&key);
            }
            removed += 1;
        }
        if removed == 0 {
            return Ok(0);
        }

        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_secs())
            .unwrap_or_default();
        let backup_path = Self::sibling_path_with_suffix(path, &format!(".bak-{stamp}"));
        fs::copy(path, &backup_path).with_context(|| {
            format!(
                "failed to write Codex config backup {}",
                backup_path.display()
            )
        })?;
        Self::write_file_via_temp_rename(path, &document.to_string())?;
        Ok(removed)
    }

    #[cfg(windows)]
    fn resolve_wsl_trust_paths(
        wsl_path: &Path,
        distro: &str,
        project_path: &str,
    ) -> Option<(PathBuf, String, PathBuf)> {
        let script = r#"cfg="${CODEX_HOME:-$HOME/.codex}/config.toml"
mkdir -p "$(dirname "$cfg")" || exit 1
target="$CCPANES_TRUST_TARGET"
case "$target" in
  "~"|"~/") target="$HOME" ;;
  "~/"*) target="$HOME/${target:2}" ;;
esac
cd -- "$target" || exit 1
cwd="$(pwd -P)" || exit 1
printf '%s\n%s\n%s\n' "$(wslpath -w "$cfg")" "$cwd" "$(wslpath -w "$cwd/.git")""#;
        let output = crate::run_wsl_script_via_stdin(
            wsl_path,
            distro,
            script,
            &[("CCPANES_TRUST_TARGET", project_path)],
        )?;
        let stdout = String::from_utf8_lossy(&output.stdout);
        let mut lines = stdout.lines().map(|line| line.trim_end_matches('\r'));
        let config_path = PathBuf::from(lines.next()?);
        let project_path = lines.next()?.to_string();
        let dot_git_path = PathBuf::from(lines.next()?);
        // argv 时代的坏数据形态是「exit 0 + 空行」——空值必须视为失败
        if config_path.as_os_str().is_empty() || project_path.is_empty() {
            return None;
        }
        Some((config_path, project_path, dot_git_path))
    }

    #[cfg(windows)]
    pub(super) fn ensure_yolo_wsl_project_trust(
        wsl_path: &Path,
        distro: &str,
        project_path: &str,
        yolo_mode: bool,
    ) {
        if !yolo_mode {
            return;
        }
        let Some((config_path, project_path, dot_git_path)) =
            Self::resolve_wsl_trust_paths(wsl_path, distro, project_path)
        else {
            tracing::warn!(
                distro,
                project_path,
                "codex(wsl): failed to resolve project trust paths; continuing launch"
            );
            return;
        };
        match Self::cleanup_dirty_wsl_trust_keys_at(&config_path) {
            Ok(0) => {}
            Ok(removed) => info!(
                config = %config_path.display(),
                distro,
                removed,
                "codex(wsl): removed malformed cc-panes project trust keys"
            ),
            Err(error) => tracing::warn!(
                config = %config_path.display(),
                distro,
                error = %error,
                "codex(wsl): failed to clean malformed project trust keys; continuing launch"
            ),
        }
        let dot_git_content = fs::read_to_string(dot_git_path).ok();
        let trust_keys = Self::wsl_project_trust_keys(&project_path, dot_git_content.as_deref());
        match Self::prewrite_trusted_projects_at(&config_path, &trust_keys, true, None) {
            Ok(true) => info!(
                config = %config_path.display(),
                distro,
                project_path,
                trust_keys = ?trust_keys,
                "codex(wsl): trusted YOLO launch directory"
            ),
            Ok(false) => {}
            Err(error) => tracing::warn!(
                config = %config_path.display(),
                distro,
                project_path,
                error = %error,
                "codex(wsl): failed to prewrite YOLO project trust; continuing launch"
            ),
        }
    }

    #[cfg(not(windows))]
    pub(super) fn ensure_yolo_wsl_project_trust(
        _wsl_path: &Path,
        _distro: &str,
        _project_path: &str,
        _yolo_mode: bool,
    ) {
    }
}

#[cfg(test)]
#[path = "wsl_trust_tests.rs"]
mod tests;
