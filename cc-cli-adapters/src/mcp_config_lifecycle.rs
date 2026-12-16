//! Claude may reuse its MCP path when handing a foreground session to a job.
//! PTY exit is therefore a retirement signal, not permission to delete immediately.
//! Unknown/legacy files have no retirement evidence and are deliberately retained.
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

pub const RETIRED_CONFIG_RETENTION: Duration = Duration::from_secs(7 * 24 * 60 * 60);

fn is_claude_config(name: &str) -> bool {
    let Some(id) = name
        .strip_prefix("wsl-claude-mcp-")
        .or_else(|| name.strip_prefix("mcp-"))
        .and_then(|name| name.strip_suffix(".json"))
    else {
        return false;
    };
    // PTY ids are UUIDs. In particular, mcp-pi-*.json is not ours.
    id.len() == 36
        && id.bytes().enumerate().all(|(index, ch)| {
            if [8, 13, 18, 23].contains(&index) {
                ch == b'-'
            } else {
                ch.is_ascii_hexdigit()
            }
        })
}

fn marker_path(config: &Path) -> PathBuf {
    config.with_extension("json.retired")
}

/// Called only when the owning PTY actually exits or is killed. Repeated exit
/// notifications do not restart the retention period. No credentials are copied.
pub fn retire_config(config: &Path) -> io::Result<()> {
    if !config
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(is_claude_config)
        || !config.is_file()
    {
        return Ok(());
    }
    match fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(marker_path(config))
    {
        Ok(mut marker) => marker.write_all(b"cc-panes-claude-retired-v1\n"),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(()),
        Err(error) => Err(error),
    }
}

/// Clear retirement before publishing a newly generated config at this path.
pub fn prepare_config(config: &Path) -> io::Result<()> {
    match fs::remove_file(marker_path(config)) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

/// A file's age alone cannot prove its session is dead. Only our explicit exit
/// markers permit collection; files without one survive daemon/app restarts.
pub fn collect_retired_configs(data_dir: &Path, current_file: &str) {
    collect_at(data_dir, current_file, SystemTime::now());
}

fn collect_at(data_dir: &Path, current_file: &str, now: SystemTime) {
    let Ok(entries) = fs::read_dir(data_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name == current_file || !is_claude_config(&name) {
            continue;
        }
        let config = entry.path();
        let marker = marker_path(&config);
        // Do not follow symlinks for either the config or its ownership marker.
        let regular = |path: &Path| fs::symlink_metadata(path).is_ok_and(|m| m.is_file());
        if !regular(&config)
            || !regular(&marker)
            || fs::read(&marker).ok().as_deref() != Some(b"cc-panes-claude-retired-v1\n")
        {
            continue;
        }
        let expired = fs::metadata(&marker)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|modified| now.duration_since(modified).ok())
            .is_some_and(|age| age > RETIRED_CONFIG_RETENTION);
        if expired {
            if let Err(error) = fs::remove_file(&config).and_then(|_| fs::remove_file(&marker)) {
                tracing::warn!(path = %config.display(), %error, "Failed to collect retired Claude MCP config");
            }
        }
    }
}

#[cfg(test)]
#[path = "mcp_config_lifecycle_tests.rs"]
mod tests;
