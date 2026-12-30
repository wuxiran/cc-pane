use super::{
    collect_scan_roots, index_reader, root_of_transcript, should_skip_file, RootContext, ScanRoot,
    SessionIndexQuery, SessionIndexScanReport, SessionIndexService,
};
use crate::repository::{Database, HistoryRepository, SessionIndexRepository};
use crate::services::{LaunchHistoryService, WorkspaceService};
use chrono::Utc;
use std::fs;
use std::path::Path;
use std::sync::Arc;
use tempfile::tempdir;

#[test]
fn parses_claude_fixture_message_count_cwd_prompts_and_last_summary() {
    let dir = tempdir().expect("temp dir");
    let path = dir.path().join("claude-session.jsonl");
    fs::write(
        &path,
        include_str!("../../tests/fixtures/session_index/claude.jsonl"),
    )
    .expect("write fixture");

    let parsed = index_reader("claude")
        .unwrap()
        .parse(&path)
        .expect("parse claude");
    assert_eq!(parsed.session_id, "claude-session");
    assert_eq!(parsed.cwd, "/workspace/alpha");
    assert_eq!(parsed.first_prompt, "Investigate the session index");
    assert_eq!(parsed.last_summary, "The indexed result is ready");
    assert_eq!(parsed.message_count, 4);
}

#[test]
fn parses_codex_fixture_message_count_meta_and_last_summary() {
    let dir = tempdir().expect("temp dir");
    let path = dir.path().join("rollout-session.jsonl");
    fs::write(
        &path,
        include_str!("../../tests/fixtures/session_index/codex.jsonl"),
    )
    .expect("write fixture");

    let parsed = index_reader("codex")
        .unwrap()
        .parse(&path)
        .expect("parse codex");
    assert_eq!(parsed.session_id, "019f9550-2ba8-72e0-bb93-a41016243883");
    assert_eq!(parsed.cwd, "/workspace/beta");
    assert_eq!(parsed.first_prompt, "Build the indexed history view");
    assert_eq!(parsed.last_summary, "Session history is complete");
    assert_eq!(parsed.message_count, 4);
}

#[test]
fn parses_pi_fixture_from_active_tree_branch() {
    let dir = tempdir().expect("temp dir");
    let path = dir.path().join("unrelated-name.jsonl");
    fs::write(
        &path,
        include_str!("../../tests/fixtures/session_index/pi.jsonl"),
    )
    .expect("write fixture");

    let parsed = index_reader("pi").unwrap().parse(&path).expect("parse Pi");
    assert_eq!(parsed.session_id, "pi-session-2026-08-18");
    assert_eq!(parsed.cwd, "/workspace/pi");
    assert_eq!(
        parsed.header_timestamp.as_deref(),
        Some("2026-08-18T00:00:00.000Z")
    );
    assert_eq!(parsed.first_prompt, "Build the Pi session index");
    assert_eq!(parsed.last_summary, "Current branch summary is ready");
    assert_eq!(parsed.message_count, 6);
}

#[test]
fn unchanged_mtime_and_size_skip_body_io() {
    assert!(should_skip_file(Some((123, 456)), 123, 456));
    assert!(!should_skip_file(Some((123, 456)), 124, 456));
    assert!(!should_skip_file(Some((123, 456)), 123, 457));
    assert!(!should_skip_file(None, 123, 456));
}

#[test]
fn second_scan_of_unchanged_file_reads_zero_transcript_bytes() {
    let dir = tempdir().expect("temp dir");
    let path = dir.path().join("claude-session.jsonl");
    fs::write(
        &path,
        include_str!("../../tests/fixtures/session_index/claude.jsonl"),
    )
    .expect("write fixture");
    let db = Arc::new(Database::new_in_memory().expect("db"));
    let repo = Arc::new(SessionIndexRepository::new(db.clone()));
    let service = SessionIndexService::new(
        repo,
        Arc::new(LaunchHistoryService::new(Arc::new(HistoryRepository::new(
            db,
        )))),
        Arc::new(WorkspaceService::new(dir.path().join("workspaces"))),
    );
    let root = ScanRoot {
        cli_tool: "claude",
        path: dir.path().to_path_buf(),
        source: "local",
        wsl_distro: None,
        wsl_default_distro: false,
    };

    let mut first = SessionIndexScanReport::default();
    service
        .scan_file(&root, &path, &[], &mut first)
        .expect("first scan");
    assert_eq!(first.files_parsed, 1);
    assert!(first.bytes_read > 0);

    let mut second = SessionIndexScanReport::default();
    service
        .scan_file(&root, &path, &[], &mut second)
        .expect("second scan");
    assert_eq!(second.files_skipped, 1);
    assert_eq!(second.files_parsed, 0);
    assert_eq!(second.bytes_read, 0);
}

/// 子任务记录不是能续接的会话：混进列表后点它必然启动失败。
#[test]
fn subagent_transcripts_are_not_listed_as_sessions() {
    let dir = tempdir().expect("temp dir");
    let projects = dir.path().join("projects");
    let project = projects.join("-workspace-alpha");
    let subagents = project.join("main-session").join("subagents");
    fs::create_dir_all(&subagents).expect("dirs");
    for path in [
        project.join("main-session.jsonl"),
        project.join("agent-old.jsonl"),
        subagents.join("agent-new.jsonl"),
    ] {
        fs::write(
            &path,
            include_str!("../../tests/fixtures/session_index/claude.jsonl"),
        )
        .expect("write fixture");
    }
    let db = Arc::new(Database::new_in_memory().expect("db"));
    let service = SessionIndexService::new(
        Arc::new(SessionIndexRepository::new(db.clone())),
        Arc::new(LaunchHistoryService::new(Arc::new(HistoryRepository::new(
            db,
        )))),
        Arc::new(WorkspaceService::new(dir.path().join("workspaces"))),
    );
    let report = service
        .scan_roots(vec![ScanRoot {
            cli_tool: "claude",
            path: projects,
            source: "local",
            wsl_distro: None,
            wsl_default_distro: false,
        }])
        .expect("scan");
    assert_eq!(report.files_seen, 1);
    let ids: Vec<_> = service
        .repo
        .get_sessions_by_ids(&["main-session", "agent-old", "agent-new"].map(String::from))
        .expect("lookup")
        .into_iter()
        .map(|entry| entry.session_id)
        .collect();
    assert_eq!(ids, ["main-session"]);
}

/// 登录账号目录里的会话也被扫到，列出来的条目能看出属于哪个账号；
/// 默认目录里的会话不带账号归属。
#[test]
fn login_account_dirs_are_scanned_and_entries_carry_their_account() {
    use crate::models::provider::{AccountKind, Provider, ProviderAccount, ProviderType};
    use crate::services::ProviderService;

    let dir = tempdir().expect("temp dir");
    let base = fs::canonicalize(dir.path()).expect("canonical temp dir");
    let account_dir = base.join("login-accounts").join("claude-abc123");
    let account_file = account_dir
        .join("projects")
        .join("-workspace-app")
        .join("account-session.jsonl");
    let default_file = base
        .join("default")
        .join("projects")
        .join("-workspace-app")
        .join("default-session.jsonl");
    let fixture = include_str!("../../tests/fixtures/session_index/claude.jsonl");
    // 会话 id 取自文件名：两个目录里各放一条会话。
    for path in [&account_file, &default_file] {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, fixture).unwrap();
    }

    let providers = Arc::new(ProviderService::new(base.join("providers.json")));
    providers
        .add_provider(Provider {
            id: "anthropic".to_string(),
            name: "Anthropic".to_string(),
            provider_type: ProviderType::Anthropic,
            accounts: vec![
                ProviderAccount {
                    id: "default".to_string(),
                    name: "默认".to_string(),
                    secret: Some("sk-test".to_string()),
                    ..ProviderAccount::default()
                },
                ProviderAccount {
                    id: "claude-abc123".to_string(),
                    name: "个人号".to_string(),
                    kind: AccountKind::Login,
                    cli_tool: Some("claude".to_string()),
                    config_dir: Some(account_dir.to_string_lossy().into_owned()),
                    ..ProviderAccount::default()
                },
            ],
            ..Provider::default()
        })
        .expect("add provider");

    let db = Arc::new(Database::new_in_memory().expect("db"));
    let service = SessionIndexService::new(
        Arc::new(SessionIndexRepository::new(db.clone())),
        Arc::new(LaunchHistoryService::new(Arc::new(HistoryRepository::new(
            db,
        )))),
        Arc::new(WorkspaceService::new(base.join("workspaces"))),
    );
    // 没接供应商服务：没有账号目录。
    assert!(service.login_account_roots().is_empty());
    service.set_provider_service(providers);

    // 账号目录出现在扫描根里。
    let account_projects = account_dir.join("projects");
    let ctx = RootContext::for_home(&base).with_providers(&service.provider_list());
    let account_root = collect_scan_roots(&ctx, Vec::new(), &[], false)
        .into_iter()
        .find(|root| root.path == account_projects)
        .expect("the account dir is a scan root");
    assert_eq!(account_root.cli_tool, "claude");

    // 扫账号目录和（模拟的）默认目录各一个文件。
    let mut report = SessionIndexScanReport::default();
    service
        .scan_file(&account_root, &account_file, &[], &mut report)
        .expect("scan account transcript");
    let default_root = ScanRoot {
        cli_tool: "claude",
        path: base.join("default").join("projects"),
        source: "local",
        wsl_distro: None,
        wsl_default_distro: false,
    };
    service
        .scan_file(&default_root, &default_file, &[], &mut report)
        .expect("scan default transcript");
    assert_eq!(report.files_parsed, 2);

    let entries = service
        .list_sessions(SessionIndexQuery::default())
        .expect("list sessions");
    assert_eq!(entries.len(), 2);
    let in_account = entries
        .iter()
        .find(|entry| Path::new(&entry.file_path) == account_file)
        .expect("account session is indexed");
    assert_eq!(in_account.provider_id.as_deref(), Some("anthropic"));
    assert_eq!(
        in_account.provider_account_id.as_deref(),
        Some("claude-abc123")
    );
    assert_eq!(in_account.provider_account_name.as_deref(), Some("个人号"));
    let in_default = entries
        .iter()
        .find(|entry| Path::new(&entry.file_path) == default_file)
        .expect("default session is indexed");
    assert_eq!(in_default.provider_account_id, None);
    assert_eq!(in_default.provider_id, None);
}

#[test]
fn transcript_paths_reveal_their_cli_and_root() {
    let root_of = |path: &str| root_of_transcript(Path::new(path));
    assert_eq!(
        root_of("/u/accounts/1/config/projects/-Users-x-repo/abc.jsonl"),
        Some(("claude", "/u/accounts/1/config/projects".into()))
    );
    assert_eq!(
        root_of("/u/.codex/sessions/2026/11/20/rollout-2026-11-20T01-02-03-abc.jsonl"),
        Some(("codex", "/u/.codex/sessions".into()))
    );
    assert_eq!(root_of("/tmp/a/b/c.jsonl"), None);
    assert_eq!(root_of("/u/projects/x/abc.json"), None);
}

/// 同一会话在两个账号目录各有一份：只算一条，用较新的那份，与扫描先后无关。
/// 再扫一遍什么都不重读。
#[test]
fn copies_of_one_session_are_indexed_once_from_the_newest_file() {
    let dir = tempdir().expect("temp dir");
    let home = fs::canonicalize(dir.path()).unwrap();
    let fixture = include_str!("../../tests/fixtures/session_index/claude.jsonl");
    let file = |account: &str, age_secs: u64| {
        let path = home.join(format!(
            "accounts/{account}/config/projects/-workspace-app/same.jsonl"
        ));
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, fixture).unwrap();
        fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(age_secs))
            .unwrap();
        path
    };
    let newest = file("a", 10);
    let stale = file("b", 1_000);
    let settings = crate::services::account_dirs::claude_settings(&["~/accounts/*/config"], None);
    let ctx = RootContext::for_home(&home).with_extra_account_dirs(settings);
    let roots = || collect_scan_roots(&ctx, Vec::new(), &[], false);
    let reversed = || roots().into_iter().rev().collect::<Vec<_>>();
    for order in [roots(), reversed()] {
        let db = Arc::new(Database::new_in_memory().expect("db"));
        let service = SessionIndexService::new(
            Arc::new(SessionIndexRepository::new(db.clone())),
            Arc::new(LaunchHistoryService::new(Arc::new(HistoryRepository::new(
                db,
            )))),
            Arc::new(WorkspaceService::new(home.join("workspaces"))),
        );
        let report = service.scan_roots(order).expect("scan");
        assert_eq!((report.files_seen, report.files_parsed), (2, 2));
        let entries = service.list_sessions(SessionIndexQuery::default()).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(Path::new(&entries[0].file_path), newest);

        let again = service.scan_roots(roots()).expect("rescan");
        assert_eq!((again.files_parsed, again.files_skipped), (0, 2));
    }
    assert!(stale.is_file());
}

#[test]
fn pi_scan_binds_a_unique_matching_launch_record() {
    let dir = tempdir().expect("temp dir");
    let db = Arc::new(Database::new_in_memory().expect("db"));
    let history = Arc::new(LaunchHistoryService::new(Arc::new(HistoryRepository::new(
        db.clone(),
    ))));
    history
        .add_with_pty_session(
            "pi-launch",
            "pi-project",
            "/workspace/pi",
            "pty-pi",
            "pi",
            "local",
            None,
            None,
            None,
            Some("/workspace/pi"),
            None,
            None,
            None,
            None,
            None,
            None,
        )
        .expect("seed Pi launch history");
    let service = SessionIndexService::new(
        Arc::new(SessionIndexRepository::new(db)),
        history.clone(),
        Arc::new(WorkspaceService::new(dir.path().join("workspaces"))),
    );
    let path = write_pi_session_file(dir.path(), "pi-unique", "/workspace/pi");
    let root = ScanRoot {
        cli_tool: "pi",
        path: dir.path().to_path_buf(),
        source: "local",
        wsl_distro: None,
        wsl_default_distro: false,
    };

    service
        .scan_file(&root, &path, &[], &mut SessionIndexScanReport::default())
        .expect("scan Pi");

    let record = history
        .find_by_pty_session_id("pty-pi")
        .expect("find history")
        .expect("record exists");
    assert_eq!(record.resume_session_id.as_deref(), Some("pi-unique"));
    assert_eq!(record.resume_source.as_deref(), Some("pi-session-file"));
}

#[test]
fn pi_scan_does_not_bind_an_ambiguous_launch_record() {
    let dir = tempdir().expect("temp dir");
    let db = Arc::new(Database::new_in_memory().expect("db"));
    let history = Arc::new(LaunchHistoryService::new(Arc::new(HistoryRepository::new(
        db.clone(),
    ))));
    for (launch_id, pty_session_id) in [
        ("pi-launch-one", "pty-pi-one"),
        ("pi-launch-two", "pty-pi-two"),
    ] {
        history
            .add_with_pty_session(
                launch_id,
                "pi-project",
                "/workspace/pi",
                pty_session_id,
                "pi",
                "local",
                None,
                None,
                None,
                Some("/workspace/pi"),
                None,
                None,
                None,
                None,
                None,
                None,
            )
            .expect("seed ambiguous Pi launch history");
    }
    let service = SessionIndexService::new(
        Arc::new(SessionIndexRepository::new(db)),
        history.clone(),
        Arc::new(WorkspaceService::new(dir.path().join("workspaces"))),
    );
    let path = write_pi_session_file(dir.path(), "pi-ambiguous", "/workspace/pi");
    let root = ScanRoot {
        cli_tool: "pi",
        path: dir.path().to_path_buf(),
        source: "local",
        wsl_distro: None,
        wsl_default_distro: false,
    };

    service
        .scan_file(&root, &path, &[], &mut SessionIndexScanReport::default())
        .expect("scan Pi");

    for pty_session_id in ["pty-pi-one", "pty-pi-two"] {
        let record = history
            .find_by_pty_session_id(pty_session_id)
            .expect("find history")
            .expect("record exists");
        assert!(record.resume_session_id.is_none());
    }
}

/// 一条待绑定的 Pi 启动记录 + 对应的会话文件。
fn pi_binding_fixture(
    dir: &std::path::Path,
    session_id: &str,
) -> (
    Arc<LaunchHistoryService>,
    SessionIndexService,
    ScanRoot,
    std::path::PathBuf,
) {
    let db = Arc::new(Database::new_in_memory().expect("db"));
    let history = Arc::new(LaunchHistoryService::new(Arc::new(HistoryRepository::new(
        db.clone(),
    ))));
    history
        .add_with_pty_session(
            "pi-launch",
            "pi-project",
            "/workspace/pi",
            "pty-pi",
            "pi",
            "local",
            None,
            None,
            None,
            Some("/workspace/pi"),
            None,
            None,
            None,
            None,
            None,
            None,
        )
        .expect("seed Pi launch history");
    let service = SessionIndexService::new(
        Arc::new(SessionIndexRepository::new(db)),
        history.clone(),
        Arc::new(WorkspaceService::new(dir.join("workspaces"))),
    );
    let path = write_pi_session_file(dir, session_id, "/workspace/pi");
    let root = ScanRoot {
        cli_tool: "pi",
        path: dir.to_path_buf(),
        source: "local",
        wsl_distro: None,
        wsl_default_distro: false,
    };
    (history, service, root, path)
}

fn pi_binding(history: &LaunchHistoryService) -> Option<String> {
    history
        .find_by_pty_session_id("pty-pi")
        .expect("find history")
        .expect("record exists")
        .resume_session_id
}

/// docs/123 S2b 第二轮 HIGH：扫描已放行后库变只读（gate 不再发许可）。Pi 绑定写的是
/// 持久的启动历史，必须和索引写入一样在写之前取许可，取不到就停、一行都不写。
#[test]
fn pi_scan_writes_nothing_once_the_gate_stops_issuing_permits() {
    let dir = tempdir().expect("temp dir");
    let (history, service, root, path) = pi_binding_fixture(dir.path(), "pi-paused");
    service.set_background_write_gate(|| None);
    let error = service
        .scan_file(&root, &path, &[], &mut SessionIndexScanReport::default())
        .expect_err("paused");
    assert_eq!(error, crate::services::BACKGROUND_WRITES_PAUSED);
    assert_eq!(pi_binding(&history), None, "no launch-history binding");
    assert!(service
        .list_sessions(SessionIndexQuery::default())
        .expect("list")
        .is_empty());
}

/// 同上：只给第一个许可（Pi 绑定那一步）。索引写入必须自己再取许可，取不到就不写。
#[test]
fn pi_scan_index_write_takes_its_own_permit() {
    let dir = tempdir().expect("temp dir");
    let (history, service, root, path) = pi_binding_fixture(dir.path(), "pi-one-permit");
    let issued = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counter = issued.clone();
    service.set_background_write_gate(move || {
        (counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0)
            .then(crate::services::BackgroundWritePermit::unrestricted)
    });
    let error = service
        .scan_file(&root, &path, &[], &mut SessionIndexScanReport::default())
        .expect_err("paused");
    assert_eq!(error, crate::services::BACKGROUND_WRITES_PAUSED);
    assert_eq!(pi_binding(&history).as_deref(), Some("pi-one-permit"));
    assert!(service
        .list_sessions(SessionIndexQuery::default())
        .expect("list")
        .is_empty());
}

fn write_pi_session_file(
    root: &std::path::Path,
    session_id: &str,
    cwd: &str,
) -> std::path::PathBuf {
    let path = root.join(format!("{session_id}.jsonl"));
    let header = serde_json::json!({
        "type": "session",
        "version": 3,
        "id": session_id,
        "timestamp": Utc::now().to_rfc3339(),
        "cwd": cwd,
    });
    let message = serde_json::json!({
        "type": "message",
        "id": "u0000001",
        "parentId": null,
        "timestamp": Utc::now().to_rfc3339(),
        "message": { "role": "user", "content": "index this Pi session" },
    });
    fs::write(&path, format!("{header}\n{message}\n")).expect("write Pi session");
    path
}
