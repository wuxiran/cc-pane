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

    // ---- replace_user_file_atomic ----

    fn entries(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn user_file_write_never_creates_a_missing_parent() {
        let dir = tempfile::tempdir().unwrap();
        let moved = dir.path().join("moved-project");
        let path = moved.join(".ccpanes").join("specs").join("a.spec.md");

        assert!(replace_user_file_atomic(&path, "new").is_err());
        assert!(
            !moved.exists(),
            "the old project directory must not come back"
        );
    }

    #[test]
    fn user_file_write_creates_a_missing_file_in_an_existing_directory() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.spec.md");

        replace_user_file_atomic(&path, "new").unwrap();

        assert_eq!(fs::read_to_string(&path).unwrap(), "new");
        assert_eq!(entries(dir.path()), vec!["a.spec.md"]);
    }

    #[cfg(unix)]
    #[test]
    fn user_file_write_goes_through_a_symlink_and_keeps_it() {
        let dir = tempfile::tempdir().unwrap();
        let real_dir = dir.path().join("real");
        let link_dir = dir.path().join("links");
        fs::create_dir(&real_dir).unwrap();
        fs::create_dir(&link_dir).unwrap();
        let real = real_dir.join("target.md");
        fs::write(&real, "old").unwrap();
        let link = link_dir.join("a.spec.md");
        std::os::unix::fs::symlink(&real, &link).unwrap();

        replace_user_file_atomic(&link, "new").unwrap();

        assert!(fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink());
        assert_eq!(fs::read_link(&link).unwrap(), real);
        assert_eq!(fs::read_to_string(&real).unwrap(), "new");
        // 暂存在真实目标旁边，两边都没有残留
        assert_eq!(entries(&real_dir), vec!["target.md"]);
        assert_eq!(entries(&link_dir), vec!["a.spec.md"]);
    }

    #[cfg(unix)]
    #[test]
    fn user_file_write_rejects_a_dangling_symlink() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("gone").join("target.md");
        let link = dir.path().join("a.spec.md");
        std::os::unix::fs::symlink(&missing, &link).unwrap();

        assert!(replace_user_file_atomic(&link, "new").is_err());

        assert!(fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink());
        assert!(!dir.path().join("gone").exists());
        assert_eq!(entries(dir.path()), vec!["a.spec.md"]);
    }

    #[test]
    fn user_file_write_handles_a_255_byte_file_name() {
        let dir = tempfile::tempdir().unwrap();
        let name = format!("{}.spec.md", "a".repeat(255 - ".spec.md".len()));
        assert_eq!(name.len(), 255);
        let path = dir.path().join(&name);
        fs::write(&path, "old").unwrap();

        replace_user_file_atomic(&path, "new").unwrap();

        assert_eq!(fs::read_to_string(&path).unwrap(), "new");
        assert_eq!(entries(dir.path()), vec![name]);
    }

    #[test]
    fn staging_name_is_short_and_fixed_length() {
        for _ in 0..32 {
            let name = random_staging_name();
            assert_eq!(name.len(), 17, "{name}");
            assert!(
                name.starts_with(".ccp-") && name.ends_with(".tmp"),
                "{name}"
            );
            assert!(name[5..13].chars().all(|c| c.is_ascii_hexdigit()), "{name}");
        }
    }

    #[test]
    fn user_file_write_skips_a_taken_staging_name_without_touching_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.spec.md");
        fs::write(&path, "old").unwrap();
        let taken = dir.path().join(".ccp-00000000.tmp");
        fs::write(&taken, "someone else's").unwrap();
        let mut names = [".ccp-00000000.tmp", ".ccp-00000001.tmp"].into_iter();

        replace_user_file_atomic_with(&path, b"new", || names.next().unwrap().to_string()).unwrap();

        assert_eq!(fs::read_to_string(&path).unwrap(), "new");
        assert_eq!(fs::read_to_string(&taken).unwrap(), "someone else's");
        assert_eq!(entries(dir.path()), vec![".ccp-00000000.tmp", "a.spec.md"]);
    }

    #[test]
    fn failed_user_file_write_keeps_the_target_and_cleans_staging() {
        let dir = tempfile::tempdir().unwrap();
        let blocked = dir.path().join("a.spec.md");
        fs::create_dir(&blocked).unwrap();
        fs::write(blocked.join("keep"), "unchanged").unwrap();

        assert!(replace_user_file_atomic(&blocked, "new").is_err());

        assert_eq!(
            fs::read_to_string(blocked.join("keep")).unwrap(),
            "unchanged"
        );
        assert_eq!(entries(dir.path()), vec!["a.spec.md"]);
    }

    #[cfg(unix)]
    #[test]
    fn user_file_write_keeps_the_existing_mode() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.spec.md");
        for mode in [0o644, 0o640, 0o755, 0o600] {
            fs::write(&path, "old").unwrap();
            set_mode(&path, mode);
            replace_user_file_atomic(&path, "new").unwrap();
            assert_eq!(mode_of(&path), mode, "{mode:o}");
            assert_eq!(fs::read_to_string(&path).unwrap(), "new");
        }
    }

    #[cfg(unix)]
    fn running_as_root() -> bool {
        // SAFETY: geteuid 没有前置条件，不会失败。
        unsafe { libc::geteuid() == 0 }
    }

    #[cfg(unix)]
    fn make_fifo(path: &Path) {
        let status = std::process::Command::new("mkfifo")
            .arg(path)
            .status()
            .unwrap();
        assert!(status.success());
    }

    /// `fs::write` 对 0444 文件报 EACCES；暂存 + rename 只要目录可写，不能借此绕过只读。
    #[cfg(unix)]
    #[test]
    fn user_file_write_refuses_a_read_only_file() {
        if running_as_root() {
            return; // root 无视权限位，fs::write 也能写
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.spec.md");
        fs::write(&path, "old").unwrap();
        set_mode(&path, 0o444);
        assert!(fs::write(&path, "probe").is_err(), "fs::write baseline");

        let error = replace_user_file_atomic(&path, "new").unwrap_err();

        assert!(format!("{error:#}").contains("not writable"), "{error:#}");
        assert_eq!(fs::read_to_string(&path).unwrap(), "old");
        assert_eq!(mode_of(&path), 0o444);
        assert_eq!(entries(dir.path()), vec!["a.spec.md"]);
    }

    /// 已存在的非普通文件（FIFO、socket，直接或经符号链接）不能被普通文件顶掉。
    #[cfg(unix)]
    #[test]
    fn user_file_write_refuses_non_regular_targets() {
        use std::os::unix::fs::FileTypeExt;
        let dir = tempfile::tempdir().unwrap();
        let fifo = dir.path().join("fifo");
        make_fifo(&fifo);
        let socket = dir.path().join("sock");
        let _listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        let fifo_link = dir.path().join("fifo-link");
        std::os::unix::fs::symlink(&fifo, &fifo_link).unwrap();
        let socket_link = dir.path().join("sock-link");
        std::os::unix::fs::symlink(&socket, &socket_link).unwrap();

        for path in [&fifo, &socket, &fifo_link, &socket_link] {
            let error = replace_user_file_atomic(path, "new").unwrap_err();
            assert!(
                format!("{error:#}").contains("not a regular file"),
                "{}: {error:#}",
                path.display()
            );
        }

        assert!(fs::symlink_metadata(&fifo).unwrap().file_type().is_fifo());
        assert!(fs::symlink_metadata(&socket)
            .unwrap()
            .file_type()
            .is_socket());
        assert!(fs::symlink_metadata(&fifo_link)
            .unwrap()
            .file_type()
            .is_symlink());
        assert!(fs::symlink_metadata(&socket_link)
            .unwrap()
            .file_type()
            .is_symlink());
        assert_eq!(
            entries(dir.path()),
            vec!["fifo", "fifo-link", "sock", "sock-link"]
        );
    }

    /// 查目标时的非 NotFound 错误要上报，不当成「新文件」继续往下走。
    #[cfg(unix)]
    #[test]
    fn user_file_write_reports_unexpected_metadata_errors() {
        if running_as_root() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let locked = dir.path().join("locked");
        fs::create_dir(&locked).unwrap();
        let path = locked.join("a.spec.md");
        fs::write(&path, "old").unwrap();
        set_mode(&locked, 0o000);

        let result = replace_user_file_atomic(&path, "new");
        set_mode(&locked, 0o755);

        let error = result.unwrap_err();
        assert!(
            format!("{error:#}").contains("failed to inspect"),
            "{error:#}"
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), "old");
    }

    /// 行为差异（有意）：悬空链接即使链接目标的父目录存在也报错；`fs::write` 会新建目标。
    #[cfg(unix)]
    #[test]
    fn user_file_write_rejects_a_dangling_symlink_with_an_existing_parent() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("target.md");
        let link = dir.path().join("a.spec.md");
        std::os::unix::fs::symlink(&missing, &link).unwrap();

        assert!(replace_user_file_atomic(&link, "new").is_err());

        assert!(!missing.exists());
        assert!(fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink());
        assert_eq!(entries(dir.path()), vec!["a.spec.md"]);
    }

    /// 在后台线程里跑探测，限时等结果：阻塞的写打开会在这里超时，而不是挂住整个测试。
    #[cfg(unix)]
    fn probe_with_deadline(path: &Path) -> Result<Option<fs::Metadata>> {
        let (tx, rx) = std::sync::mpsc::channel();
        let path = path.to_path_buf();
        std::thread::Builder::new()
            .name("probe".into())
            .spawn(move || {
                let _ = tx.send(existing_target(&path));
            })
            .unwrap();
        rx.recv_timeout(std::time::Duration::from_secs(5))
            .expect("probe blocked: write-open on a FIFO must not wait for a reader")
    }

    /// 探测路径上的 FIFO（stat 和 open 之间被换进来的情形）：立即报错，不阻塞。
    /// 无读者时 `O_NONBLOCK` 让 open 立即 `ENXIO`；有读者时 open 成功，被句柄元数据拒绝。
    #[cfg(unix)]
    #[test]
    fn probe_returns_promptly_with_an_error_for_a_fifo() {
        use std::os::unix::fs::OpenOptionsExt;
        let dir = tempfile::tempdir().unwrap();
        let fifo = dir.path().join("fifo");
        make_fifo(&fifo);

        let error = probe_with_deadline(&fifo).unwrap_err();
        assert!(
            format!("{error:#}").contains("not a regular file"),
            "{error:#}"
        );

        let _reader = fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(&fifo)
            .unwrap();
        let error = probe_with_deadline(&fifo).unwrap_err();
        assert!(
            format!("{error:#}").contains("not a regular file"),
            "{error:#}"
        );
    }

    /// 探测不跟随链接：目标在解析之后被换成链接（哪怕指向可写的普通文件）也报错。
    #[cfg(unix)]
    #[test]
    fn probe_does_not_follow_a_swapped_in_symlink() {
        let dir = tempfile::tempdir().unwrap();
        let elsewhere = dir.path().join("elsewhere.md");
        fs::write(&elsewhere, "other").unwrap();
        let link = dir.path().join("a.spec.md");
        std::os::unix::fs::symlink(&elsewhere, &link).unwrap();

        let error = probe_with_deadline(&link).unwrap_err();
        assert!(
            format!("{error:#}").contains("not a regular file"),
            "{error:#}"
        );
        assert_eq!(fs::read_to_string(&elsewhere).unwrap(), "other");
    }
}
