//! 锁住会话索引对各 CLI 的支持范围：扫描根及顺序、额外根目录、转录目录反推。
//! 来自 #301：期望值在收口前的旧代码上写好并通过，有意改动的地方在该条测试里注明。
use super::cli_sessions::RootContext;
use super::session_index_roots::collect_scan_roots;
use super::session_index_service::{index_reader, root_of_transcript};
use crate::models::{WslDistro, WslDistroState};
use std::path::Path;

fn distro() -> WslDistro {
    WslDistro {
        name: " Ubuntu ".to_string(),
        state: WslDistroState::Running,
        wsl_version: 2,
        is_default: true,
        default_user: Some("alice".to_string()),
        already_imported: false,
    }
}

#[test]
fn index_roots_keep_their_order_and_wsl_paths() {
    let ctx = RootContext::for_home(Path::new("/nowhere/home"));
    let roots = collect_scan_roots(&ctx, Vec::new(), &[distro()], true);
    let order: Vec<_> = roots.iter().map(|r| (r.source, r.cli_tool)).collect();
    // 有意改动（#302）：WSL 下也索引 Claude，旧代码漏了它，没有刻意排除的理由。
    assert_eq!(
        order,
        vec![
            ("local", "claude"),
            ("local", "codex"),
            ("local", "pi"),
            ("local", "omp"),
            ("wsl", "claude"),
            ("wsl", "codex"),
            ("wsl", "pi"),
            ("wsl", "omp"),
        ]
    );
    let wsl: Vec<_> = roots[4..]
        .iter()
        .map(|r| r.path.to_string_lossy().into_owned())
        .collect();
    assert_eq!(
        wsl,
        vec![
            r"\\wsl$\Ubuntu\home\alice\.claude\projects",
            r"\\wsl$\Ubuntu\home\alice\.codex\sessions",
            r"\\wsl$\Ubuntu\home\alice\.pi\agent\sessions",
            r"\\wsl$\Ubuntu\home\alice\.omp\agent\sessions",
        ]
    );
}

#[test]
fn only_claude_and_codex_accept_extra_roots() {
    let dir = tempfile::tempdir().unwrap();
    let extra = ["claude", "codex", "pi", "omp", "gemini"]
        .map(|cli| {
            let path = dir.path().join(cli);
            std::fs::create_dir_all(&path).unwrap();
            (cli.to_string(), path.to_string_lossy().into_owned())
        })
        .to_vec();
    let ctx = RootContext::for_home(Path::new("/nowhere/home"));
    let roots = collect_scan_roots(&ctx, [extra.clone(), extra].concat(), &[], false);
    let ours: Vec<_> = roots
        .iter()
        .filter(|r| r.path.starts_with(dir.path()))
        .map(|r| (r.cli_tool, r.source))
        .collect();
    assert_eq!(ours, vec![("claude", "local"), ("codex", "local")]);
}

/// `rollout-` 开头的文件只可能是 Codex：找不到 sessions 上级时不能落到 Claude。
#[test]
fn rollout_files_never_count_as_claude() {
    assert!(root_of_transcript(Path::new("/u/projects/x/rollout-1.jsonl")).is_none());
    let nested = Path::new("/u/projects/sessions/2026/rollout-1.jsonl");
    assert_eq!(root_of_transcript(nested).unwrap().0, "codex");
}

#[test]
fn unsupported_clis_are_refused_by_the_parser() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.jsonl");
    std::fs::write(&path, "{\"type\":\"user\"}\n").unwrap();
    assert_eq!(
        index_reader("gemini")
            .and_then(|reader| reader.parse(&path))
            .unwrap_err(),
        "Unsupported session CLI: gemini"
    );
}
