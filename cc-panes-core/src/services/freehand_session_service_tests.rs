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
