//! 改写用户配置前的一次性备份，以及「这份备份是不是我们写的」。
//!
//! `config.toml.bak` 是常见名字，卸载时不能按名字删。每写一份备份，就在数据目录登记它的
//! 路径与内容哈希；卸载时两者都对得上才删，否则保留。登记里没有配置内容（可能含密钥）。
//! 旧版本写的备份没有登记，按「不确定」保留。

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

/// 数据目录下的登记目录：每份备份一个文件，应用与 daemon 同时写也不会互相覆盖。
const LEDGER_DIR: &str = "config-backups";

#[derive(Serialize, Deserialize)]
struct BackupRecord {
    path: String,
    sha256: String,
}

fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

/// 登记文件与登记的路径。按规范路径登记：`~/.codex` 是链接时，写入与卸载看到的写法可能不同。
fn record_location(data_dir: &Path, backup: &Path) -> Result<(PathBuf, String)> {
    let path = fs::canonicalize(backup)?.to_string_lossy().into_owned();
    let entry = data_dir
        .join(LEDGER_DIR)
        .join(format!("{}.json", sha256_hex(path.as_bytes())));
    Ok((entry, path))
}

/// 把 `source` 备份到 `backup`。`backup` 已存在（多半是用户自己的）时不覆盖、不登记。
///
/// `data_dir` 为 `None` 时只备份不登记：用于卸载时本来就不清的位置（WSL 内、Cursor、项目目录）。
/// 登记失败只记日志：后果是卸载时保留这份备份。
pub fn back_up_once(source: &Path, backup: &Path, data_dir: Option<&Path>) -> Result<()> {
    let content =
        fs::read(source).with_context(|| format!("failed to read {}", source.display()))?;
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        // 配置里可能有密钥：从创建起就只有本人可读，再换成原文件的权限。
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = match options.open(backup) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::AlreadyExists => return Ok(()),
        Err(error) => {
            return Err(error)
                .with_context(|| format!("failed to write config backup {}", backup.display()))
        }
    };
    let written = file.write_all(&content).and_then(|()| file.sync_all());
    #[cfg(unix)]
    let written = written
        .and_then(|()| fs::metadata(source))
        .and_then(|source| file.set_permissions(source.permissions()));
    drop(file);
    if let Err(error) = written {
        // 半截文件会占住「已存在则不覆盖」的位置。
        let _ = fs::remove_file(backup);
        return Err(error)
            .with_context(|| format!("failed to write config backup {}", backup.display()));
    }

    if let Some(data_dir) = data_dir {
        if let Err(error) = record(data_dir, backup, &content) {
            tracing::warn!(
                backup = %backup.display(),
                %error,
                "failed to record config backup; uninstall will keep it"
            );
        }
    }
    Ok(())
}

fn record(data_dir: &Path, backup: &Path, content: &[u8]) -> Result<()> {
    let (entry, path) = record_location(data_dir, backup)?;
    let record = BackupRecord {
        path,
        sha256: sha256_hex(content),
    };
    crate::fs_atomic::write_atomic(&entry, serde_json::to_string(&record)?)
}

/// 卸载清理：只有登记过、且内容自那以后没变的备份才删。返回是否删除；
/// `false` = 不能确认是我们写的，已原样保留。
pub fn remove_own_backup(data_dir: &Path, backup: &Path) -> Result<bool> {
    let Some(entry) = own_backup_entry(data_dir, backup) else {
        return Ok(false);
    };
    fs::remove_file(backup)?;
    let _ = fs::remove_file(entry);
    Ok(true)
}

fn own_backup_entry(data_dir: &Path, backup: &Path) -> Option<PathBuf> {
    // 我们只写普通文件；链接是用户放的。
    if !fs::symlink_metadata(backup).ok()?.is_file() {
        return None;
    }
    let (entry, path) = record_location(data_dir, backup).ok()?;
    let record: BackupRecord = serde_json::from_slice(&fs::read(&entry).ok()?).ok()?;
    let unchanged = record.path == path && record.sha256 == sha256_hex(&fs::read(backup).ok()?);
    unchanged.then_some(entry)
}

#[cfg(test)]
#[path = "config_backup_tests.rs"]
mod tests;
