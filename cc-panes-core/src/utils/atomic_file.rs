use std::ffi::OsStr;
use std::fs;
use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

/// 最终文件权限策略。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ModePolicy {
    /// 私有（默认）：临时文件一创建就是 0600；目标已存在时取「原权限 ∩ 0600」，
    /// 只会收紧、绝不放宽。用于可能含密钥的配置（env、headers、token……）。
    Private,
    /// 沿用目标原权限（不存在则按进程 umask 新建）。用于用户项目里的普通文件，
    /// 避免 CC-Panes 悄悄改掉用户文件的权限。目标已存在时临时文件仍以 0600 创建，
    /// 写完后再改成原权限，写入过程中不会比原文件更开放。
    PreserveExisting,
}

/// Unix 下目标最终应有的权限位；`None` 表示不显式设置（沿用创建时的 umask 结果）。
#[cfg(unix)]
fn final_mode(path: &Path, policy: ModePolicy) -> Option<u32> {
    use std::os::unix::fs::PermissionsExt;
    let existing = fs::metadata(path)
        .ok()
        .filter(|metadata| metadata.is_file())
        .map(|metadata| metadata.permissions().mode() & 0o7777);
    match policy {
        ModePolicy::Private => Some(existing.map_or(0o600, |mode| mode & 0o600)),
        ModePolicy::PreserveExisting => existing,
    }
}

/// 创建临时文件（`create_new`：不跟随、不复用任何已存在的路径）。
fn create_staging_file(temp_path: &Path, private_from_start: bool) -> std::io::Result<File> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    if private_from_start {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    #[cfg(not(unix))]
    let _ = private_from_start;
    options.open(temp_path)
}

/// 写临时文件并 `sync_all()`——rename 前确保数据真正落盘，避免断电后目标为 0 字节。
fn write_and_sync(
    temp_path: &Path,
    target: &Path,
    content: &[u8],
    policy: ModePolicy,
) -> Result<()> {
    #[cfg(unix)]
    let mode = final_mode(target, policy);
    #[cfg(unix)]
    let private_from_start = policy == ModePolicy::Private || mode.is_some();
    #[cfg(not(unix))]
    let private_from_start = {
        let _ = (target, policy);
        true
    };
    let mut file = create_staging_file(temp_path, private_from_start)
        .with_context(|| format!("failed to create temp file {}", temp_path.display()))?;
    #[cfg(unix)]
    if let Some(mode) = mode {
        use std::os::unix::fs::PermissionsExt;
        // 显式 fchmod：不受 umask 影响，结果确定。
        file.set_permissions(fs::Permissions::from_mode(mode))
            .with_context(|| format!("failed to chmod temp file {}", temp_path.display()))?;
    }
    file.write_all(content)
        .with_context(|| format!("failed to write temp file {}", temp_path.display()))?;
    file.sync_all()
        .with_context(|| format!("failed to fsync temp file {}", temp_path.display()))?;
    Ok(())
}

/// 原子写（同目录临时文件 + fsync + rename），**私有权限**：Unix 上临时文件以 0600
/// 创建，目标已存在时保留「原权限与 0600 中更严的」，绝不放宽。
///
/// Windows：不做 ACL 处理，新文件继承父目录 ACL（未验证是否足够私密）。
pub fn write_atomic(path: &Path, content: impl AsRef<[u8]>) -> Result<()> {
    write_atomic_with_policy(path, content.as_ref(), ModePolicy::Private)
}

/// 原子写，但沿用目标原有权限（不存在则按 umask 新建）。只用于用户项目里的普通文件
/// （例如本地历史还原），不要用于可能含密钥的配置。
pub fn write_atomic_preserving_mode(path: &Path, content: impl AsRef<[u8]>) -> Result<()> {
    write_atomic_with_policy(path, content.as_ref(), ModePolicy::PreserveExisting)
}

fn write_atomic_with_policy(path: &Path, content: &[u8], policy: ModePolicy) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("failed to create parent directory {}", parent.display()))?;
    }

    let temp_path = sibling_temp_path(path);
    if let Err(error) = write_and_sync(&temp_path, path, content, policy) {
        let _ = fs::remove_file(&temp_path);
        return Err(error);
    }

    let result = replace_file(&temp_path, path);
    if result.is_err() {
        let _ = fs::remove_file(&temp_path);
    }
    result
}

fn sibling_temp_path(path: &Path) -> PathBuf {
    let mut file_name = path
        .file_name()
        .unwrap_or_else(|| OsStr::new("cc-panes"))
        .to_os_string();
    file_name.push(format!(
        ".tmp-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or_default()
    ));
    path.with_file_name(file_name)
}

fn replace_file(temp_path: &Path, path: &Path) -> Result<()> {
    // std::fs::rename already replaces files on Windows (MOVEFILE_REPLACE_EXISTING)
    // as well as Unix. Never delete the destination to retry a failed rename:
    // a missing/locked source or another I/O failure would destroy the last good file.
    // https://doc.rust-lang.org/std/fs/fn.rename.html
    fs::rename(temp_path, path).with_context(|| {
        format!(
            "failed to replace {} with temp file {}",
            path.display(),
            temp_path.display(),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn write_atomic_creates_new_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");

        write_atomic(&path, "a = 1\n").unwrap();

        assert_eq!(fs::read_to_string(path).unwrap(), "a = 1\n");
    }

    #[test]
    fn write_atomic_replaces_existing_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        fs::write(&path, "old\n").unwrap();

        write_atomic(&path, "new\n").unwrap();

        assert_eq!(fs::read_to_string(path).unwrap(), "new\n");
    }

    #[test]
    fn failed_rename_never_deletes_the_previous_file() {
        let dir = tempfile::tempdir().unwrap();
        let destination = dir.path().join("config.json");
        fs::write(&destination, "last good configuration").unwrap();

        // A source can disappear or become inaccessible after staging. The old
        // Windows delete-then-retry path destroyed the destination on this error.
        assert!(replace_file(&dir.path().join("missing.tmp"), &destination).is_err());
        assert_eq!(
            fs::read_to_string(&destination).unwrap(),
            "last good configuration"
        );
    }

    #[test]
    fn failed_atomic_replace_preserves_the_destination_and_cleans_staging() {
        let dir = tempfile::tempdir().unwrap();
        let destination = dir.path().join("config");
        fs::create_dir(&destination).unwrap();
        fs::write(destination.join("keep"), "unchanged").unwrap();

        assert!(write_atomic(&destination, "replacement").is_err());
        assert_eq!(
            fs::read_to_string(destination.join("keep")).unwrap(),
            "unchanged"
        );
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[cfg(windows)]
    #[test]
    fn locked_staging_file_does_not_remove_the_previous_configuration() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = tempfile::tempdir().unwrap();
        let destination = dir.path().join("config.json");
        let staging = dir.path().join("staging.tmp");
        fs::write(&destination, "last good configuration").unwrap();
        fs::write(&staging, "replacement").unwrap();
        // Permit reads/writes but not deletion/rename of the source. The target
        // remains removable, exercising the old fallback's data-loss sequence.
        let locked = fs::OpenOptions::new()
            .read(true)
            .share_mode(0x00000001 | 0x00000002)
            .open(&staging)
            .unwrap();
        let replaced = replace_file(&staging, &destination);
        drop(locked);
        assert!(replaced.is_err());
        assert_eq!(
            fs::read_to_string(destination).unwrap(),
            "last good configuration"
        );
        assert_eq!(fs::read_to_string(staging).unwrap(), "replacement");
    }

    #[cfg(unix)]
    fn mode_of(path: &Path) -> u32 {
        use std::os::unix::fs::PermissionsExt;
        fs::metadata(path).unwrap().permissions().mode() & 0o7777
    }

    #[cfg(unix)]
    fn set_mode(path: &Path, mode: u32) {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn private_write_keeps_0600_and_never_loosens() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("shared-mcp.json");

        write_atomic(&path, "{}").unwrap();
        assert_eq!(mode_of(&path), 0o600, "new files are private");

        write_atomic(&path, "{\"a\":1}").unwrap();
        assert_eq!(mode_of(&path), 0o600, "a 0600 file stays 0600");

        set_mode(&path, 0o644);
        write_atomic(&path, "{}").unwrap();
        assert_eq!(mode_of(&path), 0o600, "wider modes are tightened to 0600");

        set_mode(&path, 0o400);
        write_atomic(&path, "{}").unwrap();
        assert_eq!(mode_of(&path), 0o400, "stricter modes are kept");
    }

    #[cfg(unix)]
    #[test]
    fn staging_file_is_never_group_or_world_readable() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("config.json");
        fs::write(&target, "old").unwrap();
        set_mode(&target, 0o644);
        for policy in [ModePolicy::Private, ModePolicy::PreserveExisting] {
            let staging = dir.path().join(format!("staging-{policy:?}"));
            // 创建后、写入前的瞬间权限：就是写入窗口期间别人能看到的权限
            drop(create_staging_file(&staging, true).unwrap());
            assert_eq!(mode_of(&staging) & 0o077, 0, "{policy:?}");
            fs::remove_file(&staging).unwrap();
        }
        // 写入路径本身：Private 下临时文件以 0600 创建（final_mode 不会放宽）
        assert_eq!(final_mode(&target, ModePolicy::Private), Some(0o600));
    }

    #[cfg(unix)]
    #[test]
    fn preserving_write_keeps_existing_mode() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("run.sh");
        fs::write(&path, "old").unwrap();
        set_mode(&path, 0o755);

        write_atomic_preserving_mode(&path, "new").unwrap();

        assert_eq!(fs::read_to_string(&path).unwrap(), "new");
        assert_eq!(mode_of(&path), 0o755);
    }
}
