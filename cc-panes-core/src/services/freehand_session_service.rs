//! Freehand 会话列表 — 从 `$FREEHAND_HOME/sessions/` 读取（默认 `~/.freehand/sessions/`）。
//!
//! 目录布局（freehand-ai 0.1.3 `session.py` 的 `create()`）：
//! ```text
//! ~/.freehand/sessions/<id>/          id = "%Y%m%d-%H%M%S-<6 位 hex>"
//!   session.json  { id, cwd, project, created("%Y-%m-%dT%H:%M:%S%z"), interactive, title? }
//!   .state/meta.json                  有过模型调用后才出现（turn 数），mtime ≈ 最近活动
//! ```
//! 目录名即 `freehand --resume <id>` 可用的 resume id（Freehand 按前缀匹配，完整 id 必然唯一）。
//! 交互会话在 TUI 启动时就建目录（回答完「是否信任此目录」之后），所以启动后扫目录能拿到 id。
//!
//! 只做本机：WSL 里的 Freehand 会话在发行版的 `~/.freehand` 下，v1 不采集（docs/118）。

use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

#[derive(Debug, Serialize, Clone)]
pub struct FreehandSession {
    pub id: String,
    /// session.json 的 `project`（选中的项目目录），缺省回落 `cwd`。
    pub project_path: String,
    pub cwd: String,
    /// 秒级时间戳：`.state/meta.json` 或 session.json 的 mtime。
    pub modified_at: u64,
    pub file_path: String,
    /// session.json 的 `title`（Freehand 首轮后才写，可能缺）。
    pub description: String,
    /// session.json 的 `created`（毫秒），用于「启动后新建」判定。
    #[serde(default)]
    pub created_at_ms: Option<u64>,
    pub interactive: bool,
}

/// `$FREEHAND_HOME/sessions`，与 Freehand 自己的 `sessions_dir()` 同口径。
pub fn sessions_root() -> Option<PathBuf> {
    cc_cli_adapters::freehand_home().map(|home| home.join("sessions"))
}

fn mtime_secs(path: &Path) -> Option<u64> {
    let modified = fs::metadata(path).ok()?.modified().ok()?;
    Some(
        modified
            .duration_since(SystemTime::UNIX_EPOCH)
            .ok()?
            .as_secs(),
    )
}

/// `%Y-%m-%dT%H:%M:%S%z`（如 `2026-12-06T10:15:00+0800`）→ 毫秒；带冒号的 RFC3339 也认。
fn parse_created_ms(raw: &str) -> Option<u64> {
    let raw = raw.trim();
    let parsed = DateTime::parse_from_str(raw, "%Y-%m-%dT%H:%M:%S%z")
        .or_else(|_| DateTime::parse_from_rfc3339(raw))
        .ok()?;
    u64::try_from(parsed.with_timezone(&Utc).timestamp_millis()).ok()
}

fn str_field<'a>(json: &'a Value, key: &str) -> Option<&'a str> {
    json.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

fn parse_session_dir(dir: &Path) -> Option<FreehandSession> {
    let id = dir.file_name()?.to_str()?.to_string();
    if id.is_empty() || id.starts_with('.') {
        return None;
    }
    let session_json = dir.join("session.json");
    let raw = fs::read_to_string(&session_json).ok()?;
    let json: Value = serde_json::from_str(&raw).ok()?;
    if !json.is_object() {
        return None;
    }
    let cwd = str_field(&json, "cwd").unwrap_or("").to_string();
    let project_path = str_field(&json, "project").unwrap_or(&cwd).to_string();
    let meta = dir.join(".state").join("meta.json");
    let modified_at = mtime_secs(&meta).or_else(|| mtime_secs(&session_json))?;
    Some(FreehandSession {
        id,
        project_path,
        cwd,
        modified_at,
        file_path: session_json.to_string_lossy().into_owned(),
        description: str_field(&json, "title").unwrap_or("").to_string(),
        created_at_ms: str_field(&json, "created").and_then(parse_created_ms),
        interactive: json
            .get("interactive")
            .and_then(Value::as_bool)
            .unwrap_or(true),
    })
}

pub(crate) fn collect_all(root: &Path) -> Vec<FreehandSession> {
    let Ok(entries) = fs::read_dir(root) else {
        return Vec::new();
    };
    entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .filter_map(|path| parse_session_dir(&path))
        .collect()
}

/// 路径比较：去尾分隔符、统一斜杠；再比一次 canonicalize 后的形态（macOS 上 Freehand 记的是
/// `Path.cwd()`，`/tmp` 会变成 `/private/tmp`）。
fn path_variants(path: &str) -> Vec<String> {
    let norm = |value: &str| {
        value
            .trim()
            .trim_end_matches(['/', '\\'])
            .replace('\\', "/")
    };
    let mut variants = vec![norm(path)];
    if let Ok(real) = fs::canonicalize(path.trim()) {
        let real = norm(&real.to_string_lossy());
        if !variants.contains(&real) {
            variants.push(real);
        }
    }
    variants
}

fn session_matches(session: &FreehandSession, wanted: &[String]) -> bool {
    [&session.cwd, &session.project_path]
        .into_iter()
        .filter(|value| !value.is_empty())
        .any(|value| {
            path_variants(value)
                .iter()
                .any(|variant| wanted.contains(variant))
        })
}

fn sort_and_truncate(mut sessions: Vec<FreehandSession>, limit: usize) -> Vec<FreehandSession> {
    sessions.sort_by_key(|session| std::cmp::Reverse(session.modified_at));
    sessions.truncate(limit);
    sessions
}

/// 列出指定项目（cwd 或 project 字段匹配）下的交互会话，按最近活动降序。
pub fn list_sessions(project_path: &str, limit: usize) -> Result<Vec<FreehandSession>, String> {
    let Some(root) = sessions_root() else {
        return Ok(Vec::new());
    };
    Ok(list_sessions_in(&root, project_path, limit))
}

pub(crate) fn list_sessions_in(
    root: &Path,
    project_path: &str,
    limit: usize,
) -> Vec<FreehandSession> {
    let wanted = path_variants(project_path);
    sort_and_truncate(
        collect_all(root)
            .into_iter()
            .filter(|session| session.interactive && session_matches(session, &wanted))
            .collect(),
        limit,
    )
}

/// 列出全部交互会话，按最近活动降序。
pub fn list_all_sessions(limit: usize) -> Result<Vec<FreehandSession>, String> {
    let Some(root) = sessions_root() else {
        return Ok(Vec::new());
    };
    Ok(sort_and_truncate(
        collect_all(&root)
            .into_iter()
            .filter(|session| session.interactive)
            .collect(),
        limit,
    ))
}

/// 在 `after` 之后新建、cwd 匹配的最新交互会话 id（启动后 resume id 落库用）。
///
/// `created` 只到秒，且 Freehand 在回答完信任提示后才建目录：允许比 `after` 早 2s。
pub fn detect_session_after(cwd: &str, after: SystemTime) -> Result<Option<String>, String> {
    let Some(root) = sessions_root() else {
        return Ok(None);
    };
    detect_session_after_in(&root, cwd, after)
}

pub(crate) fn detect_session_after_in(
    root: &Path,
    cwd: &str,
    after: SystemTime,
) -> Result<Option<String>, String> {
    let after_ms = after
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_err(|error| error.to_string())?
        .as_millis() as u64;
    let after_relaxed_ms = after_ms.saturating_sub(2_000);
    let wanted = path_variants(cwd);
    let created_ms = |session: &FreehandSession| {
        session
            .created_at_ms
            .unwrap_or_else(|| session.modified_at.saturating_mul(1000))
    };
    let mut candidates: Vec<FreehandSession> = collect_all(root)
        .into_iter()
        .filter(|session| session.interactive && session_matches(session, &wanted))
        .filter(|session| created_ms(session) >= after_relaxed_ms)
        .collect();
    // 同一秒建的两个会话靠 id 排序兜底（id 以时间戳开头）
    candidates.sort_by(|a, b| {
        created_ms(b)
            .cmp(&created_ms(a))
            .then_with(|| b.id.cmp(&a.id))
    });
    Ok(candidates.into_iter().next().map(|session| session.id))
}

#[cfg(test)]
#[path = "freehand_session_service_tests.rs"]
mod tests;
