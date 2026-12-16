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

/// 原子替换用户已有的文件，语义尽量贴近 `std::fs::write`（用于 spec 这类用户项目里的文件）：
///
/// - **不建父目录**：父目录不存在就报错（项目被移走后保存不能悄悄把旧目录建回来）；
/// - **符号链接**：先解析到真实目标，在目标所在目录里暂存并 rename，链接本身保留；
///   解析失败（悬空链接、循环）直接报错；
/// - **暂存文件名定长**：`.ccp-<8 位十六进制>.tmp`，和目标文件名长短无关，
///   不会因为长文件名超出 255 字节上限；`create_new` 撞名时换名重试，不碰已有文件；
/// - **沿用原权限**（目标不存在时按 umask 新建，和 `fs::write` 一样）；
/// - **只读文件照样拒绝**：暂存前先以写方式（不截断、不创建）打开已有目标，打不开就报错，
///   和 `fs::write` 一样——否则「暂存 + rename」只需要目录可写，会绕过文件本身的只读；
/// - **只替换普通文件**：目标（含链接解析后的目标）已存在但不是普通文件
///   （目录、FIFO、socket、设备）时报错，不拿普通文件顶掉它；
/// - 查目标时除「不存在」以外的元数据错误（权限不足等）一律上报，不当成新文件处理；
/// - 任何一步失败都删掉暂存文件，目标保持原样。
///
/// 与 `fs::write` 的有意差异：
/// - rename 会换 inode：硬链接会分开，属主变成当前用户；
/// - 悬空符号链接（即使链接目标的父目录存在）报错，`fs::write` 会顺着链接新建目标文件。
pub fn replace_user_file_atomic(path: &Path, content: impl AsRef<[u8]>) -> Result<()> {
    replace_user_file_atomic_with(path, content.as_ref(), random_staging_name)
}

/// 暂存文件名：`.ccp-` + 8 位十六进制 + `.tmp`，固定 17 字节。
fn random_staging_name() -> String {
    format!(".ccp-{:08x}.tmp", rand::random::<u32>())
}

const STAGING_ATTEMPTS: usize = 16;

fn replace_user_file_atomic_with(
    path: &Path,
    content: &[u8],
    mut next_name: impl FnMut() -> String,
) -> Result<()> {
    let target = resolve_write_target(path)?;
    let dir = match target.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.to_path_buf(),
        _ => PathBuf::from("."),
    };
    let existing = existing_target(&target)?;
    #[cfg(unix)]
    let mode = existing.as_ref().map(|metadata| {
        use std::os::unix::fs::PermissionsExt;
        metadata.permissions().mode() & 0o7777
    });
    #[cfg(not(unix))]
    let _ = &existing;

    let (temp_path, mut file) = {
        let mut attempt = 0;
        loop {
            let candidate = dir.join(next_name());
            #[cfg(unix)]
            let private_from_start = mode.is_some();
            #[cfg(not(unix))]
            let private_from_start = false;
            match create_staging_file(&candidate, private_from_start) {
                Ok(file) => break (candidate, file),
                // 撞名：别人的文件，不删，换个名字。
                Err(error)
                    if error.kind() == std::io::ErrorKind::AlreadyExists
                        && attempt + 1 < STAGING_ATTEMPTS =>
                {
                    attempt += 1;
                }
                Err(error) => {
                    return Err(error).with_context(|| {
                        format!("failed to create staging file in {}", dir.display())
                    })
                }
            }
        }
    };

    let staged = (|| -> Result<()> {
        #[cfg(unix)]
        if let Some(mode) = mode {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(fs::Permissions::from_mode(mode))
                .with_context(|| format!("failed to chmod staging file {}", temp_path.display()))?;
        }
        file.write_all(content)
            .with_context(|| format!("failed to write staging file {}", temp_path.display()))?;
        file.sync_all()
            .with_context(|| format!("failed to fsync staging file {}", temp_path.display()))?;
        Ok(())
    })();
    drop(file);
    let result = staged.and_then(|()| replace_file(&temp_path, &target));
    if result.is_err() {
        let _ = fs::remove_file(&temp_path);
    }
    result
}

/// 目标是符号链接时解析到真实文件（多级链接一并解析）；解析失败报错，不退回写链接本身。
/// 除「不存在」以外的元数据错误照样上报。
fn resolve_write_target(path: &Path) -> Result<PathBuf> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => fs::canonicalize(path)
            .with_context(|| format!("failed to resolve symlink {}", path.display())),
        Ok(_) => Ok(path.to_path_buf()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(path.to_path_buf()),
        Err(error) => Err(error).with_context(|| format!("failed to inspect {}", path.display())),
    }
}

/// 暂存之前检查（已解析的）目标：不存在返回 `None`；已存在时必须是普通文件，
/// 而且当前进程能写它（以写方式打开，不截断、不创建，跟 `fs::write` 的权限判断一致）。
///
/// Unix：直接用 `O_NONBLOCK | O_NOFOLLOW` 以写方式打开，再看**打开的句柄**的元数据。
/// 先 stat 再 open 有竞争窗口：其间目标被换成 FIFO（或指向 FIFO 的链接）时，阻塞的
/// 写打开会一直等读者——而调用方此时持有 SQLite 事务和库连接锁。`O_NONBLOCK` 让 FIFO
/// 立即失败（无读者 `ENXIO`）或立即返回（有读者，再被句柄检查拒绝）；`O_NOFOLLOW`
/// 让被换成链接的目标直接失败。
#[cfg(unix)]
fn existing_target(target: &Path) -> Result<Option<fs::Metadata>> {
    use std::os::unix::fs::OpenOptionsExt;
    let opened = fs::OpenOptions::new()
        .write(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
        .open(target);
    let file =
        match opened {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            // 打不开：区分「不是普通文件」和「普通文件但不可写」，只为错误信息准确。
            Err(open_error) => {
                return match fs::symlink_metadata(target) {
                    Ok(metadata) if !metadata.is_file() => Err(not_a_regular_file(target)),
                    Ok(_) => Err(open_error)
                        .with_context(|| format!("{} is not writable", target.display())),
                    Err(error) => Err(error)
                        .with_context(|| format!("failed to inspect {}", target.display())),
                };
            }
        };
    let metadata = file
        .metadata()
        .with_context(|| format!("failed to inspect {}", target.display()))?;
    if !metadata.is_file() {
        return Err(not_a_regular_file(target));
    }
    Ok(Some(metadata))
}

#[cfg(not(unix))]
fn existing_target(target: &Path) -> Result<Option<fs::Metadata>> {
    let metadata = match fs::symlink_metadata(target) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(error).with_context(|| format!("failed to inspect {}", target.display()))
        }
    };
    if metadata.is_file() {
        fs::OpenOptions::new()
            .write(true)
            .open(target)
            .with_context(|| format!("{} is not writable", target.display()))?;
        return Ok(Some(metadata));
    }
    Err(not_a_regular_file(target))
}

fn not_a_regular_file(target: &Path) -> anyhow::Error {
    anyhow::anyhow!(
        "refusing to replace {}: not a regular file",
        target.display()
    )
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
#[path = "atomic_file_tests.rs"]
mod tests;
