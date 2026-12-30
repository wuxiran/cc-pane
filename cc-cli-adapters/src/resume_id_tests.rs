use super::*;

#[test]
fn every_builtin_cli_declares_its_strategy() {
    let scan = |store, runtimes| SessionScan { store, runtimes };
    let expected = [
        ("claude", ResumeIdStrategy::Issued),
        ("grok", ResumeIdStrategy::Issued),
        (
            "codex",
            ResumeIdStrategy::TerminalTitle {
                fallback: scan(SessionStore::CodexRollouts, ResumeIdRuntimes::LOCAL_AND_WSL),
            },
        ),
        (
            "cursor",
            ResumeIdStrategy::DirectoryScan(scan(
                SessionStore::CursorChats,
                ResumeIdRuntimes::LOCAL_AND_WSL,
            )),
        ),
        (
            "freehand",
            ResumeIdStrategy::DirectoryScan(scan(
                SessionStore::FreehandSessions,
                ResumeIdRuntimes::LOCAL,
            )),
        ),
        (
            "antigravity",
            ResumeIdStrategy::HookReport {
                runtimes: ResumeIdRuntimes::LOCAL,
            },
        ),
        (
            "pi",
            ResumeIdStrategy::SessionIndex {
                runtimes: ResumeIdRuntimes::LOCAL_AND_WSL,
            },
        ),
        (
            "omp",
            ResumeIdStrategy::SessionIndex {
                runtimes: ResumeIdRuntimes::LOCAL_AND_WSL,
            },
        ),
        ("opencode", ResumeIdStrategy::Unsupported),
        ("gemini", ResumeIdStrategy::Unsupported),
        ("kimi", ResumeIdStrategy::Unsupported),
        ("jcode", ResumeIdStrategy::Unsupported),
        ("kiro", ResumeIdStrategy::Unsupported),
        ("fx", ResumeIdStrategy::Unsupported),
        ("muse", ResumeIdStrategy::Unsupported),
    ];
    assert_eq!(
        expected.len(),
        crate::builtin_registry().list_tools().len(),
        "新增 CLI 必须在这里写明策略"
    );
    for (cli, strategy) in expected {
        assert_eq!(resume_id_strategy_for(cli), strategy, "{cli}");
    }
    assert_eq!(
        resume_id_strategy_for("not-a-cli"),
        ResumeIdStrategy::Unsupported
    );
}

/// `supports_issued_session_id` 与策略必须说同一件事：默认实现由前者推导，覆盖时不得矛盾。
#[test]
fn issued_strategy_matches_the_capability_flag() {
    for (cli, capabilities) in crate::builtin_registry().list_capabilities() {
        let strategy = resume_id_strategy_for(&cli);
        assert_eq!(
            strategy.is_issued(),
            capabilities.supports_issued_session_id,
            "{cli}"
        );
        if strategy != ResumeIdStrategy::Unsupported {
            assert!(
                capabilities.supports_resume,
                "{cli} captures an id it cannot resume"
            );
        }
    }
}

#[test]
fn unknown_runtime_is_never_supported() {
    assert!(ResumeIdRuntimes::LOCAL_AND_WSL.supports("wsl"));
    assert!(!ResumeIdRuntimes::LOCAL_AND_WSL.supports("ssh"));
    assert!(!ResumeIdRuntimes::LOCAL_AND_WSL.supports("container"));
}

#[test]
fn only_claude_needs_its_transcript_in_the_config_dir() {
    let needing: Vec<String> = crate::builtin_registry()
        .list_tools()
        .into_iter()
        .map(|tool| tool.id.clone())
        .filter(|id| resume_needs_local_transcript_for(id))
        .collect();
    assert_eq!(needing, ["claude"]);
    assert!(!resume_needs_local_transcript_for("unknown"));
}
