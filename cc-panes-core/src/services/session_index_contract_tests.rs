//! 锁住会话索引对各 CLI 的支持范围：扫描根及顺序、额外根目录、转录目录反推。
use super::session_index_learned::{merge_extra_roots, transcript_root};
use super::session_index_roots::collect_scan_roots;
use super::session_index_service::parse_session_transcript;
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
    let roots = collect_scan_roots(&[distro()], true);
    let order: Vec<_> = roots.iter().map(|r| (r.source, r.cli_tool)).collect();
    // WSL 下不索引 Claude：这是现有的支持范围。
    assert_eq!(
        order,
        vec![
            ("local", "claude"),
            ("local", "codex"),
            ("local", "pi"),
            ("local", "omp"),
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
    let mut roots = Vec::new();
    merge_extra_roots(&mut roots, extra.clone());
    merge_extra_roots(&mut roots, extra);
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
    assert!(transcript_root(Path::new("/u/projects/x/rollout-1.jsonl")).is_none());
    let nested = Path::new("/u/projects/sessions/2026/rollout-1.jsonl");
    assert_eq!(transcript_root(nested).unwrap().0, "codex");
}

#[test]
fn unsupported_clis_are_refused_by_the_parser() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.jsonl");
    std::fs::write(&path, "{\"type\":\"user\"}\n").unwrap();
    assert_eq!(
        parse_session_transcript("gemini", &path).unwrap_err(),
        "Unsupported session CLI: gemini"
    );
}
