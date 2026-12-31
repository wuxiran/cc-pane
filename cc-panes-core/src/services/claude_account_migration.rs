//! 切换 Claude 账号后，把会话的 transcript 复制到当前账号目录，
//! 让重启后的 `claude --resume <uuid>` 在新账号下也能续接原对话。
//!
//! 当前账号由设置里的额外账号目录与指针文件决定（见 [`super::account_dirs`]），没配置就没有账号切换。
//! transcript 在 `<配置目录>/projects/<项目目录>/<uuid>.jsonl`，子 agent 记录在同级的 `<uuid>/` 目录。
//! 各账号的 `projects/` 互不相通。
//!
//! 只复制不移动：旧账号保留原件，复制失败也不会丢对话。

use crate::models::settings::AccountDirSettings;
use serde::Serialize;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use super::account_dirs;
use super::cli_sessions::{session_roots, store, RootContext, RootPurpose};

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum TranscriptMigrationStatus {
    /// 已从别的账号复制到当前账号。
    Copied,
    /// 当前账号下已有（且不比源文件旧），无需复制。
    AlreadyPresent,
    /// 所有账号目录里都找不到这个会话，重启后将是新对话。
    NotFound,
    /// id 不合法（防路径穿越）。
    InvalidId,
    /// 复制出错。
    Failed,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TranscriptMigrationResult {
    pub resume_id: String,
    pub status: TranscriptMigrationStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PrepareClaudeRelaunchResult {
    /// 当前账号名；没配置或读不到时为 None（此时不做迁移，退化为普通重启）。
    pub account_id: Option<String>,
    pub results: Vec<TranscriptMigrationResult>,
}

/// 只允许 uuid 这类单段名字，防止 `..`、分隔符造成路径穿越。
fn is_safe_component(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// 在若干 `projects/` 根下找 `<项目目录>/<uuid>.jsonl`（只扫一层项目目录）。
fn find_transcript(roots: &[PathBuf], resume_id: &str, skip_root: &Path) -> Option<PathBuf> {
    let file_name = format!("{resume_id}.jsonl");
    for root in roots {
        if root == skip_root {
            continue;
        }
        let Ok(entries) = fs::read_dir(root) else {
            continue;
        };
        for entry in entries.flatten() {
            let candidate = entry.path().join(&file_name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

fn modified(path: &Path) -> Option<std::time::SystemTime> {
    fs::metadata(path).and_then(|m| m.modified()).ok()
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> io::Result<()> {
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let target = dst.join(entry.file_name());
        let file_type = entry.file_type()?;
        if file_type.is_dir() {
            copy_dir_recursive(&entry.path(), &target)?;
        } else if file_type.is_file() {
            // 目标里已有且不旧的文件保留（可能是新账号下续写过的）。
            let keep_existing = match (modified(&target), modified(&entry.path())) {
                (Some(dst_time), Some(src_time)) => dst_time >= src_time,
                _ => false,
            };
            if !keep_existing {
                fs::copy(entry.path(), &target)?;
            }
        }
    }
    Ok(())
}

/// 两份都续写过时，较旧的 `target` 里有 `source` 没有的内容，直接覆盖会丢：先另存一份。
/// `source` 只是在 `target` 后面接着写的，不用备份。
fn backup_diverged(target: &Path, source: &Path) -> io::Result<()> {
    if !target.is_file() || fs::read(source)?.starts_with(&fs::read(target)?) {
        return Ok(());
    }
    let millis = std::time::SystemTime::now()
        .duration_since(std::time::SystemTime::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis());
    fs::copy(target, target.with_extension(format!("jsonl.bak-{millis}")))?;
    Ok(())
}

/// 把 `source`（`<projects>/<proj>/<uuid>.jsonl`）及同名子目录复制到 `target_projects/<proj>/`。
fn copy_transcript(source: &Path, target_projects: &Path) -> io::Result<bool> {
    let project_dir_name = source.parent().and_then(Path::file_name).ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidInput, "transcript has no project dir")
    })?;
    let file_name = source.file_name().ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidInput, "transcript has no file name")
    })?;
    let target_dir = target_projects.join(project_dir_name);
    let target = target_dir.join(file_name);

    let copied = match (modified(&target), modified(source)) {
        (Some(dst_time), Some(src_time)) if dst_time >= src_time => false,
        _ => {
            fs::create_dir_all(&target_dir)?;
            backup_diverged(&target, source)?;
            fs::copy(source, &target)?;
            true
        }
    };

    if let Some(stem) = source.file_stem() {
        let side_dir = source.with_file_name(stem);
        if side_dir.is_dir() {
            copy_dir_recursive(&side_dir, &target_dir.join(stem))?;
        }
    }
    Ok(copied)
}

/// 把一批 Claude 会话的 transcript 迁到 `target_config_dir`（某个账号的 Claude 配置目录）。
pub fn migrate_transcripts(
    settings: &AccountDirSettings,
    home: &Path,
    resume_ids: &[String],
    target_config_dir: &Path,
) -> Vec<TranscriptMigrationResult> {
    let target_projects = target_config_dir.join("projects");
    let roots: Vec<PathBuf> = store("claude")
        .map(|store| {
            let ctx = RootContext::for_home(home).with_extra_account_dirs(settings.clone());
            session_roots(store, &ctx, RootPurpose::Lookup)
        })
        .unwrap_or_default()
        .into_iter()
        .map(|root| root.dir)
        .collect();
    resume_ids
        .iter()
        .map(|resume_id| {
            let resume_id = resume_id.trim().to_string();
            let result =
                |status, source: Option<&Path>, error: Option<String>| TranscriptMigrationResult {
                    resume_id: resume_id.clone(),
                    status,
                    source: source.map(|p| p.display().to_string()),
                    error,
                };
            if !is_safe_component(&resume_id) {
                return result(TranscriptMigrationStatus::InvalidId, None, None);
            }
            let in_target = find_transcript(
                std::slice::from_ref(&target_projects),
                &resume_id,
                Path::new(""),
            );
            let source = find_transcript(&roots, &resume_id, &target_projects);
            match (source, in_target) {
                (None, Some(_)) => result(TranscriptMigrationStatus::AlreadyPresent, None, None),
                (None, None) => result(TranscriptMigrationStatus::NotFound, None, None),
                (Some(source), _) => match copy_transcript(&source, &target_projects) {
                    Ok(true) => result(TranscriptMigrationStatus::Copied, Some(&source), None),
                    Ok(false) => result(
                        TranscriptMigrationStatus::AlreadyPresent,
                        Some(&source),
                        None,
                    ),
                    Err(error) => result(
                        TranscriptMigrationStatus::Failed,
                        Some(&source),
                        Some(error.to_string()),
                    ),
                },
            }
        })
        .collect()
}

/// 重启 Claude 会话前调用：找出当前账号，把这些会话的 transcript 复制过去。
pub fn prepare_claude_relaunch(
    settings: &AccountDirSettings,
    resume_ids: &[String],
) -> PrepareClaudeRelaunchResult {
    let Some(home) = dirs::home_dir() else {
        return PrepareClaudeRelaunchResult {
            account_id: None,
            results: Vec::new(),
        };
    };
    prepare_claude_relaunch_in(settings, &home, resume_ids)
}

fn prepare_claude_relaunch_in(
    settings: &AccountDirSettings,
    home: &Path,
    resume_ids: &[String],
) -> PrepareClaudeRelaunchResult {
    match account_dirs::current_account(settings, "claude", home) {
        Some((account_id, config_dir)) => PrepareClaudeRelaunchResult {
            account_id: Some(account_id),
            results: migrate_transcripts(settings, home, resume_ids, &config_dir),
        },
        None => PrepareClaudeRelaunchResult {
            account_id: None,
            results: Vec::new(),
        },
    }
}

/// 所有 `projects/` 根下这个会话的 transcript（只扫一层项目目录），不含 `skip_root`。
fn transcript_candidates(roots: &[PathBuf], resume_id: &str, skip_root: &Path) -> Vec<PathBuf> {
    let file_name = format!("{resume_id}.jsonl");
    roots
        .iter()
        .filter(|root| !super::cli_sessions::same_dir(root, skip_root))
        .filter_map(|root| fs::read_dir(root).ok())
        .flat_map(|entries| entries.flatten())
        .map(|entry| entry.path().join(&file_name))
        .filter(|candidate| candidate.is_file())
        .collect()
}

/// 调用方给的 transcript 路径（来自会话索引）：必须形如 `<…>/projects/<项目目录>/<id>.jsonl`。
/// 这个值经 adapter options 传进来，调用方不可信，形状不对一律不用。
fn validated_hint(hint: &Path, resume_id: &str) -> Option<PathBuf> {
    let file_ok = hint
        .file_name()
        .is_some_and(|name| name.to_string_lossy() == format!("{resume_id}.jsonl"));
    let under_projects = hint
        .parent()
        .and_then(Path::parent)
        .and_then(Path::file_name)
        .is_some_and(|name| name == "projects");
    (hint.is_absolute() && file_ok && under_projects && hint.is_file()).then(|| hint.to_path_buf())
}

/// `--resume` 前调用：保证 `target_config_dir`（这次启动的 Claude 真正读的配置目录）下有
/// 这个会话最新的 transcript。
///
/// Claude 只在自己的配置目录里找会话，而同一个会话可能是别的启动器（各自用
/// 不同的 `CLAUDE_CONFIG_DIR`）建的；换了启动器之后直接 resume 就是
/// `No conversation found`。这里在已知位置（`extra_roots` + 会话索引给的 `hint`）里找出最新
/// 的一份，比目标里的新就复制过去。只复制不移动。
pub fn ensure_resume_transcript(
    resume_id: &str,
    target_config_dir: &Path,
    hint: Option<&Path>,
    extra_roots: &[PathBuf],
) -> TranscriptMigrationResult {
    let resume_id = resume_id.trim().to_string();
    let result = |status, source: Option<&Path>, error: Option<String>| TranscriptMigrationResult {
        resume_id: resume_id.clone(),
        status,
        source: source.map(|p| p.display().to_string()),
        error,
    };
    if !is_safe_component(&resume_id) {
        return result(TranscriptMigrationStatus::InvalidId, None, None);
    }
    let target_projects = target_config_dir.join("projects");
    let in_target = find_transcript(
        std::slice::from_ref(&target_projects),
        &resume_id,
        Path::new(""),
    );
    let newest_source = hint
        .and_then(|hint| validated_hint(hint, &resume_id))
        .filter(|hint| {
            !hint
                .parent()
                .and_then(Path::parent)
                .is_some_and(|root| super::cli_sessions::same_dir(root, &target_projects))
        })
        .into_iter()
        .chain(transcript_candidates(
            extra_roots,
            &resume_id,
            &target_projects,
        ))
        .max_by_key(|path| modified(path));
    let Some(source) = newest_source else {
        let status = if in_target.is_some() {
            TranscriptMigrationStatus::AlreadyPresent
        } else {
            TranscriptMigrationStatus::NotFound
        };
        return result(status, None, None);
    };
    // 目标里那份不比任何来源旧：说明一直在这个目录里续写，什么都不用做。
    if let Some(existing) = &in_target {
        if modified(existing) >= modified(&source) {
            return result(TranscriptMigrationStatus::AlreadyPresent, None, None);
        }
    }
    match copy_transcript(&source, &target_projects) {
        Ok(true) => result(TranscriptMigrationStatus::Copied, Some(&source), None),
        Ok(false) => result(
            TranscriptMigrationStatus::AlreadyPresent,
            Some(&source),
            None,
        ),
        Err(error) => result(
            TranscriptMigrationStatus::Failed,
            Some(&source),
            Some(error.to_string()),
        ),
    }
}

/// 这个会话最新的一份 transcript（`hint` + `roots` 里按修改时间取最新）；找不到或 id 不合法为 `None`。
pub fn newest_transcript(
    resume_id: &str,
    hint: Option<&Path>,
    roots: &[PathBuf],
) -> Option<PathBuf> {
    let resume_id = resume_id.trim();
    if !is_safe_component(resume_id) {
        return None;
    }
    hint.and_then(|hint| validated_hint(hint, resume_id))
        .into_iter()
        .chain(transcript_candidates(roots, resume_id, Path::new("")))
        .max_by_key(|path| modified(path))
}

/// 本机查找用的 `projects/` 根：进程环境、`~/.claude`、额外账号目录、登录账号，以及 hook 学到的
/// 目录——自定义启动程序在内部换掉配置目录时，只有后者知道记录在哪。
pub fn lookup_projects_roots() -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = store("claude")
        .map(|store| {
            session_roots(
                store,
                &RootContext::from_process_with_accounts(),
                RootPurpose::Lookup,
            )
        })
        .unwrap_or_default()
        .into_iter()
        .map(|root| root.dir)
        .collect();
    for (cli_tool, dir) in super::session_index_roots::learned_roots() {
        let dir = PathBuf::from(dir);
        if cli_tool == "claude" && !roots.contains(&dir) {
            roots.push(dir);
        }
    }
    roots
}

#[cfg(test)]
#[path = "claude_account_migration_tests.rs"]
mod tests;
