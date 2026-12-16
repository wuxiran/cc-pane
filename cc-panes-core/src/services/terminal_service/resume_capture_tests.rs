use super::*;
use cc_cli_adapters::resume_id_strategy_for;

fn plan(cli: &str, runtime_kind: &str, resuming: bool) -> CapturePlan {
    capture_plan(resume_id_strategy_for(cli), runtime_kind, resuming)
}

fn title(title_fallback: bool) -> CapturePlan {
    CapturePlan {
        title: true,
        title_fallback,
        scan: None,
    }
}

fn scan(store: SessionStore) -> CapturePlan {
    CapturePlan {
        scan: Some(store),
        ..Default::default()
    }
}

/// 与按 CLI 写死时的启动条件逐项对照。
#[test]
fn capture_matrix_matches_the_former_per_cli_conditions() {
    assert_eq!(plan("codex", "local", false), title(true));
    assert_eq!(plan("codex", "wsl", false), title(true));
    assert_eq!(plan("codex", "ssh", false), title(false));
    assert_eq!(plan("codex", "local", true), title(false));

    for runtime in ["local", "wsl"] {
        assert_eq!(
            plan("cursor", runtime, false),
            scan(SessionStore::CursorChats)
        );
    }
    assert_eq!(plan("cursor", "ssh", false), CapturePlan::default());
    assert_eq!(plan("cursor", "local", true), CapturePlan::default());

    assert_eq!(
        plan("freehand", "local", false),
        scan(SessionStore::FreehandSessions)
    );
    for (runtime, resuming) in [("wsl", false), ("ssh", false), ("local", true)] {
        assert_eq!(plan("freehand", runtime, resuming), CapturePlan::default());
    }

    for cli in ["claude", "grok", "antigravity", "pi", "omp", "opencode"] {
        assert_eq!(plan(cli, "local", false), CapturePlan::default(), "{cli}");
    }
}
