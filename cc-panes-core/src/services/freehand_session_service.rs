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
mod tests {
    use super::*;
    use std::time::Duration;

    fn write_session(root: &Path, id: &str, json: Value) {
        let dir = root.join(id);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("session.json"), json.to_string()).unwrap();
    }

    fn created(ts: DateTime<Utc>) -> String {
        ts.with_timezone(&chrono::FixedOffset::east_opt(8 * 3600).unwrap())
            .format("%Y-%m-%dT%H:%M:%S%z")
            .to_string()
    }

    #[test]
    fn parses_freehand_created_format() {
        assert_eq!(
            parse_created_ms("2026-12-06T10:15:00+0800"),
            Some(1_796_523_300_000)
        );
        // freehand 0.1.3 实机写出的样本（session.create，西八区）
        assert_eq!(
            parse_created_ms("2026-12-06T04:56:08-0800"),
            parse_created_ms("2026-12-06T12:56:08+0000")
        );
        assert_eq!(parse_created_ms("garbage"), None);
    }

    #[test]
    fn lists_sessions_for_project_by_cwd_or_project_field() {
        let root = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        let project_path = project.path().to_string_lossy().into_owned();
        let now = Utc::now();
        write_session(
            root.path(),
            "20261206-101500-aaaaaa",
            serde_json::json!({"id":"20261206-101500-aaaaaa","cwd":project_path,"project":project_path,
                "created":created(now),"interactive":true,"title":"Fix the build"}),
        );
        // worktree：cwd 在别处，project 指向项目
        write_session(
            root.path(),
            "20261206-101600-bbbbbb",
            serde_json::json!({"id":"20261206-101600-bbbbbb","cwd":"/elsewhere/wt","project":format!("{project_path}/"),
                "created":created(now),"interactive":true}),
        );
        // headless（-p）会话不进恢复列表
        write_session(
            root.path(),
            "20261206-101700-cccccc",
            serde_json::json!({"id":"20261206-101700-cccccc","cwd":project_path,"created":created(now),"interactive":false}),
        );
        write_session(
            root.path(),
            "20261206-101800-dddddd",
            serde_json::json!({"id":"20261206-101800-dddddd","cwd":"/other","created":created(now),"interactive":true}),
        );
        fs::create_dir_all(root.path().join("not-a-session")).unwrap();

        let mut ids: Vec<String> = list_sessions_in(root.path(), &project_path, 10)
            .into_iter()
            .map(|session| session.id)
            .collect();
        ids.sort();
        assert_eq!(
            ids,
            vec!["20261206-101500-aaaaaa", "20261206-101600-bbbbbb"]
        );

        let first = list_sessions_in(root.path(), &project_path, 10)
            .into_iter()
            .find(|session| session.id == "20261206-101500-aaaaaa")
            .unwrap();
        assert_eq!(first.description, "Fix the build");
        assert!(first.created_at_ms.is_some());
    }

    #[test]
    fn detect_after_launch_skips_older_sessions_and_other_dirs() {
        let root = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        let project_path = project.path().to_string_lossy().into_owned();
        let launch = SystemTime::now();
        let launch_utc: DateTime<Utc> = launch.into();

        write_session(
            root.path(),
            "20261206-090000-old000",
            serde_json::json!({"cwd":project_path,"created":created(launch_utc - chrono::Duration::minutes(5)),"interactive":true}),
        );
        assert_eq!(
            detect_session_after_in(root.path(), &project_path, launch).unwrap(),
            None
        );

        write_session(
            root.path(),
            "20261206-101500-new000",
            // created 只到秒：截断后可能比启动时刻早不到 1s
            serde_json::json!({"cwd":project_path,"created":created(launch_utc),"interactive":true}),
        );
        write_session(
            root.path(),
            "20261206-101501-zzzzzz",
            serde_json::json!({"cwd":"/other","created":created(launch_utc + chrono::Duration::seconds(1)),"interactive":true}),
        );
        assert_eq!(
            detect_session_after_in(root.path(), &project_path, launch)
                .unwrap()
                .as_deref(),
            Some("20261206-101500-new000")
        );

        let later = launch + Duration::from_secs(60);
        assert_eq!(
            detect_session_after_in(root.path(), &project_path, later).unwrap(),
            None
        );
    }

    /// Freehand 记的是 `Path.cwd()`（已解开符号链接，macOS 上 `/tmp` → `/private/tmp`），
    /// CC-Panes 传的是登记时的路径：两边形态不同也要能对上。
    #[test]
    #[cfg(unix)]
    fn matches_symlinked_cwd_against_resolved_session_cwd() {
        let root = tempfile::tempdir().unwrap();
        let real = tempfile::tempdir().unwrap();
        let link_parent = tempfile::tempdir().unwrap();
        let link = link_parent.path().join("proj-link");
        std::os::unix::fs::symlink(real.path(), &link).unwrap();
        let resolved = fs::canonicalize(real.path()).unwrap();
        write_session(
            root.path(),
            "20261206-045608-5ebb70",
            serde_json::json!({"id":"20261206-045608-5ebb70","cwd":resolved.to_string_lossy(),
                "project":resolved.to_string_lossy(),"created":created(Utc::now()),"interactive":true}),
        );
        let ids: Vec<String> = list_sessions_in(root.path(), &link.to_string_lossy(), 5)
            .into_iter()
            .map(|session| session.id)
            .collect();
        assert_eq!(ids, vec!["20261206-045608-5ebb70"]);
    }

    #[test]
    fn missing_root_yields_nothing() {
        let root = tempfile::tempdir().unwrap();
        let missing = root.path().join("nope");
        assert!(list_sessions_in(&missing, "/x", 5).is_empty());
        assert_eq!(
            detect_session_after_in(&missing, "/x", SystemTime::now()).unwrap(),
            None
        );
    }
}
