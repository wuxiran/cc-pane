use super::context::{valid_context_session_id, ContextRequest};
use super::context_window::{ready_claude_snapshot, ready_codex_snapshot, ready_snapshot};
use super::scan_roots::{collect_scan_roots, ScanOrigin};
use super::session_files::wsl_home_from_cwd;
use super::{count_input_chars, UsageStatsService, DEFAULT_CLAUDE_CONTEXT_TOKENS};
use crate::models::provider::{Provider, ProviderConfig, ProviderModel, ProviderType};
use crate::models::{ContextUsageStatus, UsageEntry, WslDistro, WslDistroState};
use crate::repository::{Database, HistoryRepository, LaunchRecord, UsageStatsRepository};
use crate::services::cli_sessions::{ContextObservation, RootContext};
use crate::services::{LaunchHistoryService, ProviderService};
use std::collections::HashMap;
use std::fs;
use std::sync::Arc;

mod identity_regression {
    include!("usage_context_identity_tests.rs");
}

mod session_cost_service {
    use super::super::session_cost::cost_reader;
    use super::super::{SessionCostEntry, UsageStatsService};
    use crate::models::ContextUsageStatus;
    use crate::repository::{Database, HistoryRepository, UsageStatsRepository};
    use crate::services::session_cost::CostLedger;
    use crate::services::LaunchHistoryService;
    use serde_json::json;
    use std::fs;
    use std::path::Path;
    use std::sync::Arc;

    const PTY: &str = "pty-cost";
    const RESUME: &str = "11111111-2222-3333-4444-555555555555";

    fn service_with_launch(cli: &str, resume: Option<&str>) -> UsageStatsService {
        let db = Arc::new(Database::new_in_memory().unwrap());
        let history = Arc::new(LaunchHistoryService::new(Arc::new(HistoryRepository::new(
            db.clone(),
        ))));
        history
            .add_with_pty_session(
                "project", "project", "/repo", PTY, cli, "local", None, None, None, None, None,
                None, None, None, None, None,
            )
            .unwrap();
        if let Some(resume) = resume {
            history
                .update_resume_session_with_source_by_pty(PTY, resume, "issued")
                .unwrap();
        }
        UsageStatsService::new(Arc::new(UsageStatsRepository::new(db)), history)
    }

    fn seed_transcript(service: &UsageStatsService, path: &Path, resume: &str) {
        service.session_costs.lock().unwrap().insert(
            PTY.to_string(),
            SessionCostEntry {
                path: path.to_path_buf(),
                resume_id: resume.to_string(),
                ledger: CostLedger::default(),
            },
        );
    }

    fn assistant_line(id: &str, input: u64) -> String {
        format!(
            "{}\n",
            json!({
                "type": "assistant",
                "message": {
                    "id": id,
                    "model": "claude-opus-5-5",
                    "usage": { "input_tokens": input },
                },
            })
        )
    }

    #[test]
    fn codex_rate_limits_ride_along_with_the_cost_snapshot() {
        let temp = tempfile::tempdir().unwrap();
        let rollout = temp.path().join(format!("rollout-{RESUME}.jsonl"));
        let limits_only = json!({
            "timestamp": "2026-11-06T00:53:50.319Z",
            "type": "event_msg",
            "payload": {
                "type": "token_count",
                "info": null,
                "rate_limits": {
                    "primary": {"used_percent": 35.0, "window_minutes": 10080, "resets_at": 1_794_212_338},
                    "secondary": null,
                    "plan_type": "pro",
                },
            },
        });
        fs::write(&rollout, format!("{limits_only}\n")).unwrap();
        let service = service_with_launch("codex", Some(RESUME));
        seed_transcript(&service, &rollout, RESUME);

        let waiting = service.session_cost_for_pty(PTY);
        assert_eq!(waiting.status, ContextUsageStatus::Waiting);
        let limits = waiting
            .rate_limits
            .expect("limits before the first priced call");
        assert_eq!(limits.plan_type.as_deref(), Some("pro"));
        assert_eq!(limits.windows[0].used_percent, 35.0);
        assert_eq!(limits.windows[0].resets_at, Some(1_794_212_338_000));
    }

    #[test]
    fn claude_cost_snapshot_has_no_rate_limits() {
        let temp = tempfile::tempdir().unwrap();
        let main = temp.path().join(format!("{RESUME}.jsonl"));
        fs::write(&main, assistant_line("msg_1", 10)).unwrap();
        let service = service_with_launch("claude", Some(RESUME));
        seed_transcript(&service, &main, RESUME);
        let snapshot = service.session_cost_for_pty(PTY);
        assert_eq!(snapshot.status, ContextUsageStatus::Ready);
        assert!(snapshot.rate_limits.is_none());
    }

    #[test]
    fn side_files_are_the_subagent_transcripts_of_that_session_only() {
        let temp = tempfile::tempdir().unwrap();
        let main = temp.path().join("session-a.jsonl");
        let subagents = temp.path().join("session-a/subagents");
        let other = temp.path().join("session-b/subagents");
        fs::create_dir_all(&subagents).unwrap();
        fs::create_dir_all(&other).unwrap();
        fs::write(&main, "").unwrap();
        fs::write(subagents.join("agent-1.jsonl"), "").unwrap();
        fs::write(subagents.join("agent-1.meta.json"), "").unwrap();
        fs::write(other.join("agent-2.jsonl"), "").unwrap();

        let files = cost_reader("claude").unwrap().side_files(&main);
        assert_eq!(files.len(), 1);
        assert!(files[0].ends_with("session-a/subagents/agent-1.jsonl"));
        assert!(cost_reader("codex").unwrap().side_files(&main).is_empty());
    }

    #[test]
    fn cost_accumulates_across_polls_and_includes_subagents() {
        let temp = tempfile::tempdir().unwrap();
        let main = temp.path().join(format!("{RESUME}.jsonl"));
        let subagents = temp.path().join(RESUME).join("subagents");
        fs::create_dir_all(&subagents).unwrap();
        fs::write(&main, assistant_line("m1", 1_000_000)).unwrap();
        fs::write(
            subagents.join("agent-1.jsonl"),
            assistant_line("s1", 500_000),
        )
        .unwrap();
        let service = service_with_launch("claude", Some(RESUME));
        seed_transcript(&service, &main, RESUME);

        let first = service.session_cost_for_pty(PTY);
        assert_eq!(first.status, ContextUsageStatus::Ready);
        assert_eq!(first.cost_usd, Some(6.0));
        assert_eq!(first.agent_session_id.as_deref(), Some(RESUME));
        assert_eq!(first.diagnostic_code, None);

        let mut updated = fs::read_to_string(&main).unwrap();
        updated.push_str(&assistant_line("m2", 1_000_000));
        fs::write(&main, updated).unwrap();
        assert_eq!(service.session_cost_for_pty(PTY).cost_usd, Some(10.0));
    }

    #[test]
    fn cost_of_a_cleared_session_does_not_carry_over() {
        let temp = tempfile::tempdir().unwrap();
        let main = temp.path().join("old.jsonl");
        fs::write(&main, assistant_line("m1", 1_000_000)).unwrap();
        let service = service_with_launch("claude", Some(RESUME));
        seed_transcript(&service, &main, "previous-resume-id");

        // 缓存的账属于旧 resume id：丢弃，并且这个 UUID 在任何根目录下都找不到。
        let snapshot = service.session_cost_for_pty(PTY);
        assert_eq!(snapshot.cost_usd, None);
        assert_eq!(snapshot.status, ContextUsageStatus::Waiting);
        assert_eq!(
            snapshot.diagnostic_code.as_deref(),
            Some("WAITING_FIRST_RESPONSE")
        );
    }

    #[test]
    fn invalidation_forgets_the_ledger() {
        let temp = tempfile::tempdir().unwrap();
        let main = temp.path().join("session.jsonl");
        fs::write(&main, "").unwrap();
        let service = service_with_launch("claude", Some(RESUME));
        seed_transcript(&service, &main, RESUME);
        service.invalidate_context_usage(PTY);
        assert!(service.session_costs.lock().unwrap().is_empty());
    }

    #[test]
    fn no_usage_yet_is_waiting_not_zero_dollars() {
        let temp = tempfile::tempdir().unwrap();
        let main = temp.path().join("session.jsonl");
        fs::write(&main, "{}\n").unwrap();
        let service = service_with_launch("claude", Some(RESUME));
        seed_transcript(&service, &main, RESUME);
        let snapshot = service.session_cost_for_pty(PTY);
        assert_eq!(snapshot.status, ContextUsageStatus::Waiting);
        assert_eq!(snapshot.cost_usd, None);
        assert_eq!(snapshot.agent_session_id.as_deref(), Some(RESUME));
    }

    #[test]
    fn session_without_a_resume_id_is_waiting() {
        let service = service_with_launch("claude", None);
        let snapshot = service.session_cost_for_pty(PTY);
        assert_eq!(snapshot.status, ContextUsageStatus::Waiting);
    }

    #[test]
    fn clis_without_a_cost_parser_report_unsupported() {
        for (cli, resume) in [("pi", Some(RESUME)), ("gemini", None)] {
            let service = service_with_launch(cli, resume);
            let snapshot = service.session_cost_for_pty(PTY);
            assert_eq!(
                snapshot.diagnostic_code.as_deref(),
                Some("RUNTIME_UNSUPPORTED"),
                "{cli}"
            );
        }
    }

    #[test]
    fn unknown_pty_is_an_error_and_releases_the_read_guard() {
        let service = service_with_launch("claude", Some(RESUME));
        let snapshot = service.session_cost_for_pty("missing-pty");
        assert_eq!(
            snapshot.diagnostic_code.as_deref(),
            Some("SESSION_NOT_FOUND")
        );
        assert!(service.session_cost_reads.lock().unwrap().is_empty());
    }
}

fn wsl_distro(name: &str, state: WslDistroState, default_user: Option<&str>) -> WslDistro {
    WslDistro {
        name: name.to_string(),
        state,
        wsl_version: 2,
        is_default: false,
        default_user: default_user.map(str::to_string),
        already_imported: false,
    }
}

#[test]
fn count_input_chars_cases() {
    for (raw, expected) in [
        ("hello", 5),
        // unicode 按字符计
        ("中文", 2),
        // 剥离 ANSI 序列
        ("a\x1b[31mred\x1b[0m", 4),
        // 剥离控制字符，tab 除外
        ("a\x03b", 2),
        ("a\tb", 3),
    ] {
        assert_eq!(count_input_chars(raw), expected, "raw: {raw:?}");
    }
}

#[test]
fn context_session_id_validation_rejects_path_input() {
    assert!(valid_context_session_id("session-123"));
    assert!(!valid_context_session_id("../session-123"));
    assert!(!valid_context_session_id(""));
}

#[test]
fn claude_context_uses_input_and_cache_tokens_without_output() {
    let snapshot = ready_claude_snapshot(
        "claude-session",
        UsageEntry {
            date: "2026-01-01".to_string(),
            token_input: 10,
            token_output: 900,
            token_cache_read: 30,
            token_cache_creation: 40,
            model: None,
        },
        1_000_000,
        Some("claude-sonnet".to_string()),
        1,
    );

    assert_eq!(snapshot.status, ContextUsageStatus::Ready);
    assert_eq!(snapshot.used_tokens, Some(80));
    assert_eq!(snapshot.used_percentage, Some(0));
    assert_eq!(snapshot.window_source.as_deref(), Some("claude-jsonl"));
}

#[test]
fn codex_context_applies_the_12k_effective_baseline() {
    let snapshot = ready_codex_snapshot(
        "codex-session",
        UsageEntry {
            date: "2026-01-01".to_string(),
            token_input: 100_000,
            token_output: 39_000,
            token_cache_read: 0,
            token_cache_creation: 0,
            model: None,
        },
        Some(139_000),
        Some(353_000),
        Some("gpt-5.6-sol".to_string()),
        1,
    );

    assert_eq!(snapshot.used_tokens, Some(139_000));
    assert_eq!(snapshot.effective_used_tokens, Some(127_000));
    assert_eq!(snapshot.effective_window_tokens, Some(341_000));
    assert_eq!(snapshot.used_percentage, Some(37));
}

#[test]
fn percentage_overflow_returns_null_without_losing_raw_usage() {
    let snapshot = ready_snapshot(
        "overflow-session",
        u64::MAX,
        u64::MAX,
        1_000,
        1_000,
        None,
        "claude-jsonl",
        "claude-jsonl",
        1,
    );

    assert_eq!(snapshot.used_tokens, Some(u64::MAX));
    assert_eq!(snapshot.used_percentage, None);
    assert_eq!(snapshot.remaining_percentage, None);
}

fn context_request(cli: &str, model_id: Option<&str>) -> ContextRequest {
    ContextRequest {
        context: crate::services::cli_sessions::store(cli)
            .and_then(|store| store.context_reader())
            .unwrap(),
        record: LaunchRecord {
            id: 1,
            project_id: "project".to_string(),
            project_name: "Project".to_string(),
            project_path: "/tmp/project".to_string(),
            launched_at: "2026-01-01T00:00:00Z".to_string(),
            pty_session_id: Some("pty".to_string()),
            resume_session_id: Some("resume".to_string()),
            cli_tool: cli.to_string(),
            runtime_kind: "local".to_string(),
            wsl_distro: None,
            last_prompt: None,
            workspace_name: None,
            workspace_path: None,
            launch_cwd: None,
            provider_id: Some("provider".to_string()),
            provider_account_id: None,
            model_id: model_id.map(str::to_string),
            provider_selection: None,
            launch_profile_id: None,
            workspace_snapshot_id: None,
            resume_source: None,
            launch_status: None,
            failure_reason: None,
        },
        pty_session_id: "pty".to_string(),
        cli: cli.to_string(),
        resume_id: "resume".to_string(),
    }
}

fn provider_aware_service(default_model_id: Option<&str>) -> UsageStatsService {
    let db = Arc::new(Database::new_in_memory().expect("in-memory db"));
    let history = Arc::new(LaunchHistoryService::new(Arc::new(HistoryRepository::new(
        db.clone(),
    ))));
    let usage_repo = Arc::new(UsageStatsRepository::new(db));
    let config_path = tempfile::tempdir().expect("provider temp dir");
    let provider = Provider {
        id: "provider".to_string(),
        name: "Provider".to_string(),
        provider_type: ProviderType::Anthropic,
        api_key: None,
        base_url: None,
        region: None,
        project_id: None,
        aws_profile: None,
        config_dir: None,
        models: vec![ProviderModel {
            id: "claude-configured".to_string(),
            label: None,
            default_effort: None,
            context_window_tokens: Some(1_000_000),
            context_size: None,
            hidden: false,
        }],
        default_model_id: default_model_id.map(str::to_string),
        codex_wire_api: None,
        is_default: true,
        ..Provider::default()
    };
    let mut default_provider_ids = HashMap::new();
    default_provider_ids.insert("claude".to_string(), "other-provider".to_string());
    let other_provider = Provider {
        id: "other-provider".to_string(),
        name: "Other Provider".to_string(),
        provider_type: ProviderType::Anthropic,
        api_key: None,
        base_url: None,
        region: None,
        project_id: None,
        aws_profile: None,
        config_dir: None,
        models: vec![ProviderModel {
            id: "MiniMax-M3-highspeed".to_string(),
            label: None,
            default_effort: None,
            context_window_tokens: Some(1_000_000),
            context_size: None,
            hidden: false,
        }],
        default_model_id: Some("MiniMax-M3-highspeed".to_string()),
        codex_wire_api: None,
        is_default: false,
        ..Provider::default()
    };
    let config = ProviderConfig {
        schema_version: 0,
        providers: vec![provider, other_provider],
        default_provider_ids,
        default_provider_ids_version: 2,
        default_is_system: false,
    };
    let path = config_path.path().join("providers.json");
    fs::write(
        &path,
        serde_json::to_string(&config).expect("provider json"),
    )
    .expect("write provider config");
    let providers = Arc::new(ProviderService::new(path));
    UsageStatsService::new_with_provider(usage_repo, history, providers)
}

#[test]
fn claude_context_uses_launch_provider_window_when_jsonl_has_none() {
    let service = provider_aware_service(None);
    let request = context_request("claude", Some("claude-configured"));
    let snapshot = service.context_observation_snapshot(
        &request,
        Some(&ContextObservation {
            used_tokens: 80_000,
            window_tokens: None,
            window_diagnostic: None,
            model: Some("claude-configured".to_string()),
        }),
        1,
    );

    assert_eq!(snapshot.window_tokens, Some(1_000_000));
    assert_eq!(snapshot.window_source.as_deref(), Some("provider-model"));
    assert_eq!(snapshot.diagnostic_code, None);
}

/// 可用窗口算下来是 0 时显示未知，不拿它当分母。窗口来自记录还是供应商都走这同一处判断；
/// 供应商配置里填 0 在 `ProviderService` 加载时就被拒绝，到不了这里。
#[test]
fn a_zero_window_is_reported_as_unknown() {
    let service = provider_aware_service(None);
    for (cli, window) in [("claude", 0), ("codex", 0), ("codex", 12_000)] {
        let snapshot = service.context_observation_snapshot(
            &context_request(cli, Some("claude-configured")),
            Some(&ContextObservation {
                used_tokens: 80_000,
                window_tokens: Some(window),
                window_diagnostic: None,
                model: Some("claude-configured".to_string()),
            }),
            1,
        );
        assert_eq!(
            snapshot.diagnostic_code.as_deref(),
            Some("WINDOW_UNKNOWN"),
            "{cli} {window}: {snapshot:?}"
        );
        assert_eq!(snapshot.used_tokens, Some(80_000));
        assert_eq!(snapshot.window_tokens, None);
        assert_eq!(snapshot.used_percentage, None);
    }
}

#[test]
fn provider_fallback_preserves_an_invalid_jsonl_window_diagnostic() {
    let service = provider_aware_service(None);
    let request = context_request("claude", Some("claude-configured"));
    let snapshot = service.context_observation_snapshot(
        &request,
        Some(&ContextObservation {
            used_tokens: 80_000,
            window_tokens: None,
            window_diagnostic: Some("WINDOW_INVALID".to_string()),
            model: Some("claude-configured".to_string()),
        }),
        1,
    );

    assert_eq!(snapshot.window_tokens, Some(1_000_000));
    assert_eq!(snapshot.window_source.as_deref(), Some("provider-model"));
    assert_eq!(snapshot.diagnostic_code.as_deref(), Some("WINDOW_INVALID"));
}

#[test]
fn context_uses_observed_model_when_launch_provider_metadata_is_stale() {
    let service = provider_aware_service(None);
    let request = context_request("claude", Some("MiniMax-M3-highspeed"));
    let snapshot = service.context_observation_snapshot(
        &request,
        Some(&ContextObservation {
            used_tokens: 56_000,
            window_tokens: None,
            window_diagnostic: None,
            model: Some("MiniMax-M3-highspeed".to_string()),
        }),
        1,
    );

    assert_eq!(snapshot.window_tokens, Some(1_000_000));
    assert_eq!(snapshot.used_percentage, Some(6));
    assert_eq!(snapshot.window_source.as_deref(), Some("provider-model"));
}

#[test]
fn context_without_model_uses_the_launch_provider_default() {
    let service = provider_aware_service(Some("claude-configured"));
    let request = context_request("claude", None);
    let snapshot = service.context_observation_snapshot(
        &request,
        Some(&ContextObservation {
            used_tokens: 80_000,
            window_tokens: None,
            window_diagnostic: None,
            model: None,
        }),
        1,
    );

    assert_eq!(snapshot.window_tokens, Some(1_000_000));
    assert_eq!(snapshot.window_source.as_deref(), Some("provider-model"));
}

#[test]
fn codex_runtime_window_wins_over_provider_metadata() {
    let service = provider_aware_service(None);
    let request = context_request("codex", Some("claude-configured"));
    let snapshot = service.context_observation_snapshot(
        &request,
        Some(&ContextObservation {
            used_tokens: 139_000,
            window_tokens: Some(353_000),
            window_diagnostic: None,
            model: Some("claude-configured".to_string()),
        }),
        1,
    );

    assert_eq!(snapshot.window_tokens, Some(353_000));
    assert_eq!(snapshot.effective_window_tokens, Some(341_000));
    assert_eq!(snapshot.window_source.as_deref(), Some("codex-jsonl"));
}

#[test]
fn pi_context_uses_provider_window_and_pi_usage_source() {
    let service = provider_aware_service(None);
    let request = context_request("pi", Some("claude-configured"));
    let snapshot = service.context_observation_snapshot(
        &request,
        Some(&ContextObservation {
            used_tokens: 80_000,
            window_tokens: None,
            window_diagnostic: None,
            model: Some("claude-configured".to_string()),
        }),
        1,
    );

    assert_eq!(snapshot.status, ContextUsageStatus::Ready);
    assert_eq!(snapshot.used_tokens, Some(80_000));
    assert_eq!(snapshot.window_tokens, Some(1_000_000));
    assert_eq!(snapshot.window_source.as_deref(), Some("provider-model"));
    assert_eq!(snapshot.usage_source.as_deref(), Some("pi-jsonl"));
}

#[test]
fn pi_context_reports_unknown_window_without_provider_match() {
    let service = provider_aware_service(None);
    let request = context_request("pi", Some("missing-pi-model"));
    let snapshot = service.context_observation_snapshot(
        &request,
        Some(&ContextObservation {
            used_tokens: 42_000,
            window_tokens: None,
            window_diagnostic: None,
            model: Some("missing-pi-model".to_string()),
        }),
        1,
    );

    assert_eq!(snapshot.status, ContextUsageStatus::Ready);
    assert_eq!(snapshot.used_tokens, Some(42_000));
    assert_eq!(snapshot.window_tokens, None);
    assert_eq!(snapshot.window_source.as_deref(), Some("unknown"));
    assert_eq!(snapshot.diagnostic_code.as_deref(), Some("WINDOW_UNKNOWN"));
    assert_eq!(snapshot.usage_source.as_deref(), Some("pi-jsonl"));
}

#[test]
fn claude_context_falls_back_to_1m_when_no_provider_or_observed_model_match() {
    // 配置里没有任何 model 能 hit（包括 observed_model 也不命中），但 launch
    // 注入了 provider_service —— 此时 claude 必须走 1M 兜底而不是 WINDOW_UNKNOWN。
    // 验证 status=Ready、window_tokens=1M、window_source=default-fallback:1m，
    // 且 percentage 按 used/window 算出。
    let db = Arc::new(Database::new_in_memory().expect("in-memory db"));
    let history = Arc::new(LaunchHistoryService::new(Arc::new(HistoryRepository::new(
        db.clone(),
    ))));
    let usage_repo = Arc::new(UsageStatsRepository::new(db));
    let config_path = tempfile::tempdir().expect("provider temp dir");
    // provider 存在但没有任何 model 能跟 observed_model 匹配
    let provider = Provider {
        id: "provider".to_string(),
        name: "Provider".to_string(),
        provider_type: ProviderType::Anthropic,
        api_key: None,
        base_url: None,
        region: None,
        project_id: None,
        aws_profile: None,
        config_dir: None,
        models: vec![ProviderModel {
            id: "other-model".to_string(),
            label: None,
            default_effort: None,
            context_window_tokens: Some(100_000),
            context_size: None,
            hidden: false,
        }],
        default_model_id: Some("other-model".to_string()),
        codex_wire_api: None,
        is_default: true,
        ..Provider::default()
    };
    let config = ProviderConfig {
        schema_version: 0,
        providers: vec![provider],
        default_provider_ids: HashMap::new(),
        default_provider_ids_version: 2,
        default_is_system: false,
    };
    let path = config_path.path().join("providers.json");
    fs::write(
        &path,
        serde_json::to_string(&config).expect("provider json"),
    )
    .expect("write provider config");
    let providers = Arc::new(ProviderService::new(path));
    let service = UsageStatsService::new_with_provider(usage_repo, history, providers);

    let request = context_request("claude", Some("totally-unknown-model"));
    let snapshot = service.context_observation_snapshot(
        &request,
        Some(&ContextObservation {
            used_tokens: 250_000,
            window_tokens: None,
            window_diagnostic: None,
            model: Some("totally-unknown-model".to_string()),
        }),
        1,
    );

    assert_eq!(snapshot.status, ContextUsageStatus::Ready);
    assert_eq!(
        snapshot.window_tokens,
        Some(DEFAULT_CLAUDE_CONTEXT_TOKENS),
        "三层 lookup 全 miss 时 claude 必须走 1M 兜底而非 WINDOW_UNKNOWN"
    );
    assert_eq!(snapshot.effective_window_tokens, Some(1_000_000));
    assert_eq!(
        snapshot.window_source.as_deref(),
        Some("default-fallback:1m")
    );
    assert_eq!(snapshot.diagnostic_code, None);
    // 25% 占比
    assert_eq!(snapshot.used_percentage, Some(25));
}

#[test]
fn codex_does_not_get_the_claude_default_fallback() {
    // 同一个 miss 场景换成 codex —— codex 需要 `effective = window - 12_000`，
    // 没有真实 window 不能硬编，必须仍走 WINDOW_UNKNOWN。
    let db = Arc::new(Database::new_in_memory().expect("in-memory db"));
    let history = Arc::new(LaunchHistoryService::new(Arc::new(HistoryRepository::new(
        db.clone(),
    ))));
    let usage_repo = Arc::new(UsageStatsRepository::new(db));
    let config_path = tempfile::tempdir().expect("provider temp dir");
    let provider = Provider {
        id: "provider".to_string(),
        name: "Provider".to_string(),
        provider_type: ProviderType::Anthropic,
        api_key: None,
        base_url: None,
        region: None,
        project_id: None,
        aws_profile: None,
        config_dir: None,
        models: vec![],
        default_model_id: None,
        codex_wire_api: None,
        is_default: true,
        ..Provider::default()
    };
    let config = ProviderConfig {
        schema_version: 0,
        providers: vec![provider],
        default_provider_ids: HashMap::new(),
        default_provider_ids_version: 2,
        default_is_system: false,
    };
    let path = config_path.path().join("providers.json");
    fs::write(
        &path,
        serde_json::to_string(&config).expect("provider json"),
    )
    .expect("write provider config");
    let providers = Arc::new(ProviderService::new(path));
    let service = UsageStatsService::new_with_provider(usage_repo, history, providers);

    let request = context_request("codex", None);
    let snapshot = service.context_observation_snapshot(
        &request,
        Some(&ContextObservation {
            used_tokens: 50_000,
            window_tokens: None,
            window_diagnostic: None,
            model: Some("totally-unknown-model".to_string()),
        }),
        1,
    );

    assert_eq!(
        snapshot.window_tokens, None,
        "codex 三层 miss 不能套用 claude 的 1M 兜底"
    );
    assert_eq!(snapshot.diagnostic_code.as_deref(), Some("WINDOW_UNKNOWN"));
}

#[test]
fn context_uses_observed_model_suffix_when_no_provider_match() {
    // Claude Code 启动后观察到的 model 字段是 `ANTHROPIC_MODEL` 拼后缀的形式——
    // 例如 `MiniMax-M3-highspeed[1m]`。observed_model 命中后**第一层**就反解出
    // token 数，不走 Provider DB lookup——与 ccpanel `parse_context_window_from_model`
    // 对齐。
    let service = provider_aware_service(None);
    let request = context_request("claude", None);
    let snapshot = service.context_observation_snapshot(
        &request,
        Some(&ContextObservation {
            used_tokens: 200_000,
            window_tokens: None,
            window_diagnostic: None,
            model: Some("MiniMax-M3-highspeed[1m]".to_string()),
        }),
        1,
    );

    assert_eq!(snapshot.window_tokens, Some(1_000_000));
    assert_eq!(snapshot.effective_window_tokens, Some(1_000_000));
    assert_eq!(snapshot.used_percentage, Some(20));
    assert_eq!(
        snapshot.window_source.as_deref(),
        Some("provider-model"),
        "observed suffix 反解命中归类为 provider-model（与 ccpanel 一致）"
    );
    assert_eq!(snapshot.diagnostic_code, None);
}

#[test]
fn context_without_window_is_ready_with_raw_usage_and_unknown_diagnostic() {
    let db = Arc::new(Database::new_in_memory().expect("in-memory db"));
    let history = Arc::new(LaunchHistoryService::new(Arc::new(HistoryRepository::new(
        db.clone(),
    ))));
    let service = UsageStatsService::new(Arc::new(UsageStatsRepository::new(db)), history);
    let request = context_request("claude", None);
    let snapshot = service.context_observation_snapshot(
        &request,
        Some(&ContextObservation {
            used_tokens: 81_234,
            window_tokens: None,
            window_diagnostic: None,
            model: None,
        }),
        1,
    );

    assert_eq!(snapshot.status, ContextUsageStatus::Ready);
    assert_eq!(snapshot.used_tokens, Some(81_234));
    assert_eq!(snapshot.effective_used_tokens, Some(81_234));
    assert_eq!(snapshot.window_tokens, None);
    assert_eq!(snapshot.used_percentage, None);
    assert_eq!(snapshot.window_source.as_deref(), Some("unknown"));
    assert_eq!(snapshot.diagnostic_code.as_deref(), Some("WINDOW_UNKNOWN"));
}

#[test]
fn wsl_home_resolution_preserves_the_user_segment() {
    let path = wsl_home_from_cwd(
        "Ubuntu-24.04",
        "//wsl.localhost/Ubuntu-24.04/home/Alice/project",
    )
    .expect("wsl home");
    assert!(path.to_string_lossy().contains("home\\Alice"));
}

fn native() -> RootContext {
    RootContext::for_home(std::path::Path::new("/nowhere/home"))
}

#[test]
fn collect_scan_roots_windows_only() {
    let roots = collect_scan_roots(&native(), &[], true);

    assert!(roots.len() >= 2);
    assert!(roots.iter().any(|root| root.scanner.label() == "claude"));
    assert!(roots.iter().any(|root| root.scanner.label() == "codex"));
    assert!(roots.iter().any(|root| root.scanner.label() == "pi"));
    assert!(roots.iter().all(|root| root.origin == ScanOrigin::Native));
}

#[test]
fn collect_scan_roots_with_wsl() {
    let roots = collect_scan_roots(
        &native(),
        &[
            wsl_distro("Ubuntu", WslDistroState::Running, Some("alice")),
            wsl_distro("NoUser", WslDistroState::Running, None),
        ],
        true,
    );

    assert!(roots.len() >= 4);
    let wsl_roots = roots
        .iter()
        .filter(|root| matches!(root.origin, ScanOrigin::Wsl { .. }))
        .collect::<Vec<_>>();
    assert_eq!(wsl_roots.len(), 8);
    assert!(wsl_roots.iter().any(|root| {
        let path = root.path.to_string_lossy().replace('\\', "/");
        root.scanner.label() == "claude"
            && path.contains("//wsl$/Ubuntu/home/alice")
            && path.contains(".claude/projects")
    }));
    assert!(wsl_roots.iter().any(|root| {
        let path = root.path.to_string_lossy().replace('\\', "/");
        root.scanner.label() == "codex"
            && path.contains("//wsl$/Ubuntu/home/alice")
            && path.contains(".codex/sessions")
    }));
    assert!(wsl_roots.iter().any(|root| {
        let path = root.path.to_string_lossy().replace('\\', "/");
        root.scanner.label() == "pi"
            && path.contains("//wsl$/Ubuntu/home/alice")
            && path.contains(".pi/agent/sessions")
    }));
    assert!(wsl_roots.iter().any(|root| {
        let path = root.path.to_string_lossy().replace('\\', "/");
        root.scanner.label() == "omp"
            && path.contains("//wsl$/Ubuntu/home/alice")
            && path.contains(".omp/agent/sessions")
    }));
}

#[test]
fn collect_scan_roots_skips_stopped() {
    let roots = collect_scan_roots(
        &native(),
        &[wsl_distro("Ubuntu", WslDistroState::Stopped, Some("alice"))],
        true,
    );

    assert!(roots.len() >= 2);
    assert!(roots.iter().all(|root| root.origin == ScanOrigin::Native));
}

#[test]
fn collect_scan_roots_skips_wsl_when_vm_not_running() {
    // 缓存仍标 Running（最长 50 分钟 stale），但 VM 已被关掉：
    // 必须忽略 WSL 根，否则 \\wsl$ 访问会把 distro 重新唤醒。
    let roots = collect_scan_roots(
        &native(),
        &[wsl_distro("Ubuntu", WslDistroState::Running, Some("alice"))],
        false,
    );

    assert!(roots.len() >= 2);
    assert!(roots.iter().all(|root| root.origin == ScanOrigin::Native));
}

/// 登录账号目录并进用量扫描：各 CLI 取各自的会话目录，没有目录的不加，不重复加。
#[test]
fn login_account_dirs_are_added_to_usage_scan_roots() {
    use crate::models::provider::{AccountKind, Provider, ProviderAccount, ProviderType};
    let temp = tempfile::tempdir().unwrap();
    let account = |cli: &str, provider_type: ProviderType| {
        let dir = temp.path().join(format!("{cli}-acct"));
        fs::create_dir_all(dir.join("projects")).unwrap();
        fs::create_dir_all(dir.join("sessions")).unwrap();
        fs::create_dir_all(dir.join(".gemini")).unwrap();
        Provider {
            id: format!("p-{cli}"),
            provider_type,
            accounts: vec![
                ProviderAccount {
                    id: "key".to_string(),
                    ..ProviderAccount::default()
                },
                ProviderAccount {
                    id: format!("{cli}-acct"),
                    kind: AccountKind::Login,
                    cli_tool: Some(cli.to_string()),
                    config_dir: Some(dir.to_string_lossy().into_owned()),
                    ..ProviderAccount::default()
                },
            ],
            ..Provider::default()
        }
    };
    let providers = vec![
        account("claude", ProviderType::Anthropic),
        account("codex", ProviderType::OpenAI),
        account("gemini", ProviderType::Gemini),
        account("grok", ProviderType::Grok),
        account("antigravity", ProviderType::Gemini),
    ];

    // 同一个账号出现两次不会重复。
    let twice = [providers.clone(), providers].concat();
    let ctx = RootContext::for_home(temp.path()).with_providers(&twice);
    let roots = collect_scan_roots(&ctx, &[], false);

    let found: Vec<(&str, std::path::PathBuf)> = roots
        .iter()
        .filter(|root| root.path.to_string_lossy().contains("-acct"))
        .map(|root| (root.scanner.label(), root.path.clone()))
        .collect();
    assert_eq!(
        found,
        vec![
            ("claude", temp.path().join("claude-acct").join("projects")),
            ("codex", temp.path().join("codex-acct").join("sessions")),
            ("gemini", temp.path().join("gemini-acct").join(".gemini")),
            // Grok 的 archived_sessions 不存在，不加；Antigravity 没有用量解析器。
            ("grokbuild", temp.path().join("grok-acct").join("sessions")),
        ]
    );
}
