use super::*;
use crate::services::project_context_service::ProjectContextService;
use tempfile::TempDir;

fn summary(title: &str, commits: Vec<String>) -> SessionSummary {
    SessionSummary {
        title: title.to_string(),
        summary: format!("summary of {}", title),
        commits,
        date: "2026-07-03".to_string(),
    }
}

/// 初始化 .ccpanes/journal（含带自动区块标记的 index.md）的项目目录
fn init_project() -> TempDir {
    let dir = TempDir::new().expect("temp dir");
    ProjectContextService::new()
        .init_ccpanes(dir.path().to_str().unwrap())
        .expect("init ccpanes");
    dir
}

#[test]
fn get_index_on_empty_project_defaults_to_journal_0() {
    let dir = TempDir::new().expect("temp dir");
    let svc = JournalService::default();
    let index = svc
        .get_index(dir.path().to_str().unwrap())
        .expect("index ok");
    assert_eq!(index.active_file, "journal-0.md");
    assert_eq!(index.total_sessions, 0);
}

#[test]
fn get_recent_journal_returns_empty_when_no_file() {
    let dir = TempDir::new().expect("temp dir");
    let svc = JournalService::default();
    let content = svc
        .get_recent_journal(dir.path().to_str().unwrap())
        .expect("ok");
    assert_eq!(content, "");
}

#[test]
fn add_session_fails_without_index() {
    // 缺少索引时应先报错，不能留下半条记录。
    let dir = TempDir::new().expect("temp dir");
    let svc = JournalService::default();
    let err = svc
        .add_session(dir.path().to_str().unwrap(), summary("t", vec![]))
        .expect_err("no index.md");
    assert_eq!(err, "index.md does not exist");
    assert!(!crate::utils::project_dirs::machine_cache_entry(dir.path(), "journal").exists());
}

#[test]
fn add_session_appends_content_and_updates_index() {
    let dir = init_project();
    let project = dir.path().to_str().unwrap().to_string();
    let svc = JournalService::default();

    let n = svc
        .add_session(&project, summary("First task", vec!["abc1234".to_string()]))
        .expect("add ok");
    assert_eq!(n, 1);

    let journal = svc.get_recent_journal(&project).expect("read journal");
    assert!(journal.contains("## Session 1: First task"));
    assert!(journal.contains("| `abc1234` | (see git log) |"));

    let index = svc.get_index(&project).expect("index ok");
    assert_eq!(index.active_file, "journal-0.md");
    assert_eq!(index.total_sessions, 1);

    // index.md 的 session-history 表新增一行，commits 以反引号展示
    let index_md = fs::read_to_string(
        crate::utils::project_dirs::machine_cache_entry(dir.path(), "journal").join("index.md"),
    )
    .expect("read index.md");
    assert!(index_md.contains("**Total Sessions**: 1"));
    assert!(index_md.contains("| 1 |"));
    assert!(index_md.contains("`abc1234`"));
}

#[test]
fn add_session_increments_session_number() {
    let dir = init_project();
    let project = dir.path().to_str().unwrap().to_string();
    let svc = JournalService::default();

    assert_eq!(svc.add_session(&project, summary("a", vec![])).unwrap(), 1);
    assert_eq!(svc.add_session(&project, summary("b", vec![])).unwrap(), 2);

    let journal = svc.get_recent_journal(&project).expect("read journal");
    assert!(journal.contains("## Session 1: a"));
    assert!(journal.contains("## Session 2: b"));
    // 无 commit 的会话标记为 planning session
    assert!(journal.contains("(no commits - planning session)"));
}

#[test]
fn add_session_rotates_journal_file_when_max_lines_exceeded() {
    let dir = init_project();
    let project = dir.path().to_str().unwrap().to_string();
    let journal_dir = crate::utils::project_dirs::machine_cache_entry(dir.path(), "journal");

    // 把 journal-0.md 填到超过 MAX_LINES
    let big = "line\n".repeat(MAX_LINES + 1);
    fs::write(journal_dir.join("journal-0.md"), big).expect("fill journal-0");

    let svc = JournalService::default();
    let n = svc
        .add_session(&project, summary("rotated", vec![]))
        .expect("add ok");
    assert_eq!(n, 1);

    // 新会话写进 journal-1.md，index 指向新文件
    assert!(journal_dir.join("journal-1.md").exists());
    let index = svc.get_index(&project).expect("index ok");
    assert_eq!(index.active_file, "journal-1.md");

    let journal = svc.get_recent_journal(&project).expect("read latest");
    assert!(journal.contains("# Session Journal (Part 1)"));
    assert!(journal.contains("## Session 1: rotated"));
}

#[test]
fn get_latest_journal_picks_highest_numbered_file() {
    let dir = init_project();
    let project = dir.path().to_str().unwrap().to_string();
    let journal_dir = crate::utils::project_dirs::machine_cache_entry(dir.path(), "journal");
    fs::write(journal_dir.join("journal-3.md"), "part 3\n").expect("write journal-3");

    let svc = JournalService::default();
    let index = svc.get_index(&project).expect("index ok");
    assert_eq!(index.active_file, "journal-3.md");
    assert_eq!(svc.get_recent_journal(&project).expect("read"), "part 3\n");
}

#[test]
fn by_workspace_variants_resolve_under_workspaces_dir() {
    let root = TempDir::new().expect("temp dir");
    let ws_dir = root.path().join("my-ws");
    fs::create_dir_all(&ws_dir).expect("create workspace dir");
    ProjectContextService::new()
        .init_ccpanes(ws_dir.to_str().unwrap())
        .expect("init ccpanes");

    let svc = JournalService::new(root.path().to_path_buf());
    let n = svc
        .add_session_by_workspace("my-ws", summary("ws task", vec![]))
        .expect("add ok");
    assert_eq!(n, 1);

    let index = svc.get_index_by_workspace("my-ws").expect("index ok");
    assert_eq!(index.total_sessions, 1);

    let journal = svc
        .get_recent_journal_by_workspace("my-ws")
        .expect("read ok");
    assert!(journal.contains("## Session 1: ws task"));
}

#[test]
fn legacy_in_project_journal_is_read_then_migrated_on_write() {
    let dir = TempDir::new().expect("temp dir");
    let project = dir.path().to_str().unwrap().to_string();
    // A journal written by an older build inside the project.
    let legacy = dir.path().join(".ccpanes").join(".cache");
    let staging = TempDir::new().expect("staging");
    ProjectContextService::new()
        .init_ccpanes(staging.path().to_str().unwrap())
        .expect("init staging");
    let staged = crate::utils::project_dirs::machine_cache_entry(staging.path(), "journal");
    fs::create_dir_all(legacy.join("journal")).unwrap();
    for name in ["index.md", "journal-0.md"] {
        fs::copy(staged.join(name), legacy.join("journal").join(name)).unwrap();
    }

    fs::write(legacy.join("journal").join("journal-0.md"), "legacy body\n").unwrap();

    let svc = JournalService::default();
    // Reads fall back to the legacy folder until something is written.
    assert_eq!(svc.get_recent_journal(&project).unwrap(), "legacy body\n");
    assert_eq!(
        svc.add_session(&project, summary("old", vec![])).unwrap(),
        1
    );
    // The write migrated the small legacy folder, the session continues numbering from it.
    assert!(!legacy.join("journal").exists());
    assert_eq!(
        svc.add_session(&project, summary("new", vec![])).unwrap(),
        2
    );
    let machine = crate::utils::project_dirs::machine_cache_entry(dir.path(), "journal");
    assert!(machine.join("index.md").is_file());
}

#[test]
fn large_legacy_journal_continues_latest_volume_without_moving_archives() {
    use crate::utils::project_dirs;
    let dir = TempDir::new().unwrap();
    let project = dir.path().to_str().unwrap();
    let [old, _] = project_dirs::legacy_entries(dir.path(), "journal");
    fs::create_dir_all(&old).unwrap();
    fs::write(old.join("index.md"), "<!-- @@@auto:current-status -->\n- **Total Sessions**: 64\n<!-- @@@/auto:current-status -->").unwrap();
    for i in 0..64 {
        fs::write(old.join(format!("journal-{i}.md")), "prior entry\n").unwrap();
    }
    let svc = JournalService::default();
    assert_eq!(
        svc.add_session(project, summary("next", vec![])).unwrap(),
        65
    );
    assert_eq!(svc.get_index(project).unwrap().total_sessions, 65);
    let content = svc.get_recent_journal(project).unwrap();
    assert!(content.starts_with("prior entry"));
    assert!(content.contains("Session 65"));
    assert_eq!(
        fs::read_to_string(old.join("journal-63.md")).unwrap(),
        "prior entry\n"
    );
    assert!(!project_dirs::machine_cache_entry(dir.path(), "journal")
        .join("journal-0.md")
        .exists());
}
