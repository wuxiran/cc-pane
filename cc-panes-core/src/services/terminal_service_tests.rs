use super::*;

#[test]
fn cold_replay_suppression_targets_resume_failures_only() {
    use std::time::Duration;
    // 实测：Claude 对话档案从未落盘，`--resume` 报 No conversation found，失败输出被
    // 落盘、下次以 "Session restored" 重放——循环。目标缺失不分时长一律不落盘。
    assert!(should_suppress_cold_replay(
        Some("no conversation found"),
        Duration::from_secs(90)
    ));
    assert!(should_suppress_cold_replay(
        Some("session not found"),
        Duration::from_secs(1)
    ));
    // 宽特征只在很快退出时算失败启动；聊了一阵后退出的画面仍要重放。
    assert!(should_suppress_cold_replay(
        Some("error"),
        Duration::from_secs(3)
    ));
    assert!(!should_suppress_cold_replay(
        Some("error"),
        Duration::from_secs(60)
    ));
    assert!(!should_suppress_cold_replay(None, Duration::from_secs(1)));
}

#[test]
fn suppressed_sessions_are_excluded_from_output_persistence() {
    let (service, _dir) = terminal_service_for_test();
    let buffer = |line: &str| {
        let mut out = OutputBuffer::new(64, 65536);
        out.push(&format!("{line}\r\n"));
        Arc::new(Mutex::new(out))
    };
    {
        let mut dead = service.dead_buffers.lock().unwrap();
        for (id, line) in [("failed", "No conversation found"), ("normal", "hello")] {
            dead.insert(
                id.to_string(),
                DeadBufferEntry {
                    output_buffer: buffer(line),
                    replay_buffer: Arc::new(Mutex::new(ReplayBuffer::new(1024))),
                    created_at: Instant::now(),
                    exit_code: Arc::new(Mutex::new(Some(1))),
                    pid: None,
                    last_output_at: 0,
                },
            );
        }
    }
    service
        .cold_replay_suppressed
        .lock()
        .unwrap()
        .insert("failed".to_string(), Instant::now());

    assert!(service.is_cold_replay_suppressed("failed"));
    assert!(!service.is_cold_replay_suppressed("normal"));
    assert_eq!(service.session_output_ids(), vec!["normal".to_string()]);
    let outputs = service.get_all_session_outputs();
    assert!(outputs.contains_key("normal"));
    assert!(!outputs.contains_key("failed"));
}

#[test]
fn create_session_outcome_reports_the_resolved_provider_with_its_account() {
    use crate::services::provider_resolver::{ModelSource, ProviderSource};

    // 请求没点名供应商、继承到默认供应商：outcome 里要带解析出的那一家，
    // 启动历史 / 会话恢复才能把「供应商 + 账号」成对记下来。
    let managed = ResolvedProviderPlan {
        mode: ProviderMode::Managed,
        selection: LaunchProviderSelection::Inherit,
        source: ProviderSource::DefaultProvider,
        provider: Some(crate::models::provider::Provider {
            id: "provider-a".to_string(),
            ..Default::default()
        }),
        account_id: Some("default".to_string()),
        model_id: None,
        model_label: None,
        model_default_effort: None,
        model_source: ModelSource::NativeDefault,
    };
    let outcome = create_session_outcome("session".to_string(), false, &managed);
    assert_eq!(outcome.resolved_provider_id.as_deref(), Some("provider-a"));
    assert_eq!(outcome.resolved_account_id.as_deref(), Some("default"));

    let native = ResolvedProviderPlan {
        mode: ProviderMode::Native,
        source: ProviderSource::Native,
        provider: None,
        account_id: None,
        ..managed
    };
    let outcome = create_session_outcome("session".to_string(), false, &native);
    assert_eq!(outcome.resolved_provider_id, None);
    assert_eq!(outcome.resolved_account_id, None);
}
use crate::models::provider::{Provider, ProviderModel, ProviderType};
use crate::models::settings::CliLauncherOverride;
use crate::services::SharedMcpService;

// ---- 会话数据目录下发（hook 的 DataDirResolver 第一优先级）----
mod session_data_dir_env {
    use super::super::{apply_session_data_dir_env, SESSION_DATA_DIR_ENV_KEY};
    use crate::utils::PerfEnvRuntime;
    use std::collections::HashMap;
    use std::path::Path;

    fn data_dir() -> &'static Path {
        Path::new(if cfg!(windows) {
            r"C:\Users\me\.cc-panes-dev"
        } else {
            "/home/me/.cc-panes-dev"
        })
    }

    #[test]
    fn local_session_gets_data_dir_without_wslenv() {
        let mut env = HashMap::new();
        apply_session_data_dir_env(&mut env, data_dir(), PerfEnvRuntime::Local);
        assert_eq!(
            env.get(SESSION_DATA_DIR_ENV_KEY).map(String::as_str),
            Some(data_dir().to_string_lossy().as_ref())
        );
        assert!(!env.contains_key("WSLENV"));
    }

    #[test]
    fn wsl_session_gets_data_dir_and_path_translated_wslenv_entry() {
        let mut env = HashMap::new();
        apply_session_data_dir_env(&mut env, data_dir(), PerfEnvRuntime::Wsl);
        assert_eq!(
            env.get(SESSION_DATA_DIR_ENV_KEY).map(String::as_str),
            Some(data_dir().to_string_lossy().as_ref())
        );
        assert_eq!(
            env.get("WSLENV").map(String::as_str),
            Some("CC_PANES_DATA_DIR/p")
        );
    }

    /// 用户进程环境里已有 WSLENV（甚至已有同键不同 flag）时：保留其它条目、同键去重。
    #[test]
    fn wsl_session_merges_into_existing_wslenv_without_duplicates() {
        let mut env = HashMap::from([(
            "WSLENV".to_string(),
            "FOO:CC_PANES_DATA_DIR:BAR/u".to_string(),
        )]);
        apply_session_data_dir_env(&mut env, data_dir(), PerfEnvRuntime::Wsl);
        assert_eq!(
            env.get("WSLENV").map(String::as_str),
            Some("FOO:BAR/u:CC_PANES_DATA_DIR/p")
        );
    }

    #[test]
    fn ssh_session_does_not_get_data_dir() {
        let mut env = HashMap::new();
        apply_session_data_dir_env(&mut env, data_dir(), PerfEnvRuntime::Ssh);
        assert!(!env.contains_key(SESSION_DATA_DIR_ENV_KEY));
        assert!(!env.contains_key("WSLENV"));
    }
}

// ---- F5：OSC 9;4 进度徽章旁路通道单元测试 ----
//
// 验证 docs/105 F5 三条硬约束：
//   F5.1 Progress 是独立徽章通道，落盘/清除只动旁路 store，绝不触碰状态机；
//   F5.2 徽章不覆盖 hook 权威 status（此处只测旁路 store 的纯函数语义，
//        status 不重叠由 build_session_status_info 的注入点保证）；
//   F5.3 Running/Indeterminate 停更约 10s TTL 衰减，Paused/Error 黏滞。
mod osc_progress_badge {
    use super::super::osc_state_detect::{OscSignal, ProgressState};
    use super::*;

    fn store() -> parking_lot::RwLock<HashMap<String, OscProgressEntry>> {
        parking_lot::RwLock::new(HashMap::new())
    }

    fn progress(state: ProgressState, p: u8) -> OscSignal {
        OscSignal::Progress { state, progress: p }
    }

    #[test]
    fn running_signal_lands_in_store() {
        let s = store();
        apply_osc_progress_signal(&s, "sess-1", &progress(ProgressState::Running, 50));
        let badge = resolve_osc_progress(&s, "sess-1", Instant::now());
        assert_eq!(
            badge,
            Some(OscProgressBadge {
                state: OscProgressState::Running,
                progress: 50
            })
        );
    }

    #[test]
    fn explicit_clear_removes_entry() {
        let s = store();
        apply_osc_progress_signal(&s, "sess-1", &progress(ProgressState::Running, 50));
        // 9;4;0 → ProgressState::None → 显式清除
        apply_osc_progress_signal(&s, "sess-1", &progress(ProgressState::None, 0));
        assert_eq!(resolve_osc_progress(&s, "sess-1", Instant::now()), None);
        assert!(!s.read().contains_key("sess-1"));
    }

    #[test]
    fn running_decays_after_ttl_and_entry_is_dropped() {
        let s = store();
        // 直接植入一条 20s 前的 Running（超过 10s TTL）
        s.write().insert(
            "sess-1".to_string(),
            OscProgressEntry {
                badge: OscProgressBadge {
                    state: OscProgressState::Running,
                    progress: 70,
                },
                seen_at: Instant::now() - Duration::from_secs(OSC_PROGRESS_TTL_SECS + 10),
            },
        );
        assert_eq!(resolve_osc_progress(&s, "sess-1", Instant::now()), None);
        // 过期条目被 resolve 顺手清掉，避免 map 泄漏
        assert!(!s.read().contains_key("sess-1"));
    }

    #[test]
    fn running_within_ttl_still_resolves() {
        let s = store();
        s.write().insert(
            "sess-1".to_string(),
            OscProgressEntry {
                badge: OscProgressBadge {
                    state: OscProgressState::Running,
                    progress: 70,
                },
                seen_at: Instant::now() - Duration::from_secs(OSC_PROGRESS_TTL_SECS - 3),
            },
        );
        assert_eq!(
            resolve_osc_progress(&s, "sess-1", Instant::now()),
            Some(OscProgressBadge {
                state: OscProgressState::Running,
                progress: 70
            })
        );
    }

    #[test]
    fn paused_is_sticky_past_ttl() {
        let s = store();
        s.write().insert(
            "sess-1".to_string(),
            OscProgressEntry {
                badge: OscProgressBadge {
                    state: OscProgressState::Paused,
                    progress: 30,
                },
                seen_at: Instant::now() - Duration::from_secs(OSC_PROGRESS_TTL_SECS + 999),
            },
        );
        // Paused/Error 黏滞：ConEmu 协议要求显式 9;4;0 清除，不做 TTL 衰减
        assert_eq!(
            resolve_osc_progress(&s, "sess-1", Instant::now()),
            Some(OscProgressBadge {
                state: OscProgressState::Paused,
                progress: 30
            })
        );
    }

    #[test]
    fn error_is_sticky_past_ttl() {
        let s = store();
        s.write().insert(
            "sess-1".to_string(),
            OscProgressEntry {
                badge: OscProgressBadge {
                    state: OscProgressState::Error,
                    progress: 10,
                },
                seen_at: Instant::now() - Duration::from_secs(OSC_PROGRESS_TTL_SECS + 999),
            },
        );
        assert_eq!(
            resolve_osc_progress(&s, "sess-1", Instant::now()),
            Some(OscProgressBadge {
                state: OscProgressState::Error,
                progress: 10
            })
        );
    }

    #[test]
    fn badge_mapping_covers_all_states_and_clears_on_none() {
        assert_eq!(osc_badge_from_signal(ProgressState::None, 0), None);
        assert_eq!(
            osc_badge_from_signal(ProgressState::Running, 42),
            Some(OscProgressBadge {
                state: OscProgressState::Running,
                progress: 42
            })
        );
        assert_eq!(
            osc_badge_from_signal(ProgressState::Paused, 7),
            Some(OscProgressBadge {
                state: OscProgressState::Paused,
                progress: 7
            })
        );
        assert_eq!(
            osc_badge_from_signal(ProgressState::Error, 9),
            Some(OscProgressBadge {
                state: OscProgressState::Error,
                progress: 9
            })
        );
        assert_eq!(
            osc_badge_from_signal(ProgressState::Indeterminate, 0),
            Some(OscProgressBadge {
                state: OscProgressState::Indeterminate,
                progress: 0
            })
        );
    }

    #[test]
    fn non_progress_signals_are_ignored() {
        let s = store();
        // F5.1：Progress 以外的 OSC 信号绝不动旁路 store（更不进状态机）
        apply_osc_progress_signal(
            &s,
            "sess-1",
            &OscSignal::Event {
                name: "turn-end".to_string(),
            },
        );
        apply_osc_progress_signal(
            &s,
            "sess-1",
            &OscSignal::CommandExited { exit_code: Some(0) },
        );
        assert!(s.read().is_empty());
    }

    #[test]
    fn sessions_are_isolated_in_store() {
        let s = store();
        apply_osc_progress_signal(&s, "a", &progress(ProgressState::Running, 10));
        apply_osc_progress_signal(&s, "b", &progress(ProgressState::Paused, 20));
        assert_eq!(
            resolve_osc_progress(&s, "a", Instant::now()).map(|b| b.state),
            Some(OscProgressState::Running)
        );
        assert_eq!(
            resolve_osc_progress(&s, "b", Instant::now()).map(|b| b.state),
            Some(OscProgressState::Paused)
        );
    }
}

#[test]
fn issue64_output_reads_persisted_history_after_memory_is_gone() {
    let (service, _temp_dir) = terminal_service_for_test();
    crate::services::write_session_output(
        &service.app_paths,
        "persisted",
        &["first".into(), "last".into()],
    )
    .unwrap();
    assert_eq!(
        service.get_session_output("persisted", 1).unwrap().lines,
        ["last"]
    );
    assert!(service.get_session_output("../outside", 0).is_err());
}

#[test]
fn issue64_redraw_replaces_cells_instead_of_concatenating_frames() {
    let mut buffer = OutputBuffer::new(64, 65536);
    buffer.push("question\r\n✢ Seasoning…39");
    buffer.push("\r\x1b[2K· Seasoning…664");
    buffer.push("\r\x1b[2Kfinal answer\r\n");
    assert_eq!(buffer.get_recent(0), ["question", "final answer"]);
}

#[test]
fn issue64_cursor_up_redraw_collapses_frames_across_chunks() {
    let mut buffer = OutputBuffer::new(64, 65536);
    buffer.push("prompt\r\nold status\r\nold footer");
    buffer.push("\x1b[");
    buffer.push("1A\r\x1b[Jfinal answer");
    assert_eq!(buffer.get_recent(0), ["prompt", "final answer"]);
}

#[test]
fn issue64_structured_waiting_survives_stale_hook_and_spinner_output() {
    let status = Mutex::new(SessionStatus::WaitingInput);
    let last_hook = Mutex::new(Some(Instant::now() - Duration::from_secs(85 * 60)));
    let (actual, hook_active) = update_pty_status(
        &status,
        &last_hook,
        false,
        SessionStatus::Active,
        Instant::now(),
    );
    assert_eq!(actual, SessionStatus::WaitingInput);
    assert!(hook_active);
}

/// PTY 是字节流，转义序列会被切在任意位置。`strip_ansi_escapes` 对未终止的序列是
/// **整段吞掉**（连 ESC 一起），所以前半不可恢复、后半丢了前缀就当正文留下——
/// 实测残渣形如 `8;248;242m`。必须在剥离**之前**把尾巴切出来 carry 到下个 chunk。
#[test]
fn carries_an_escape_sequence_split_across_chunks() {
    let mut buffer = OutputBuffer::new(64, 65536);

    // 同一个 \x1b[38;2;248;248;242m 被切成两半分别到达。
    buffer.push("hello\u{1b}[38;2;24");
    buffer.push("8;248;242mworld\n");

    let output = buffer.get_recent(0).join("\n");
    assert_eq!(output.trim_end(), "helloworld");
    assert!(
        !output.contains("8;248;242m"),
        "转义序列的后半被当成正文留下了：{output:?}"
    );
}

#[test]
fn does_not_hold_output_hostage_for_a_stray_escape() {
    let mut buffer = OutputBuffer::new(64, 65536);

    // 孤立 ESC 后面跟着大量正文：攒满上限就该放行，不能无限扣着不吐。
    buffer.push("\u{1b}");
    buffer.push(&"x".repeat(256));
    buffer.push("\n");

    assert!(buffer.get_recent(0).join("\n").contains(&"x".repeat(64)));
}

/// OSC 可以很长：OSC 8 超链接带一条百余字符的 URL 就逼近旧的 128 上限，
/// OSC 52 往剪贴板塞 1KB 更是 1300+ 字节。超限会退回「前半被吞、后半裸奔」，
/// 所以字符串型转义必须单独给一档。
#[test]
fn carries_long_osc_sequences_that_would_bust_the_csi_limit() {
    let url = "x".repeat(600);
    let head = format!("\u{1b}]8;;https://example.com/{url}");
    let mut buffer = OutputBuffer::new(64, 1 << 20);
    buffer.push(&format!("before{head}"));
    buffer.push("\u{7}link\n");

    let output = buffer.get_recent(0).join("\n");
    assert!(output.contains("beforelink"), "{output:?}");
    assert!(
        !output.contains("example.com"),
        "OSC 载荷漏成正文：{output:?}"
    );
}

/// 前端会代答终端查询（CPR / DA / OSC 颜色）。回显开着时把回复写下去，它会变成
/// 屏幕上的可见垃圾（`^[[1;1R` 这类），**并且**进入 slave 的输入队列污染下一个读
/// stdin 的程序——Orca 那边的症状是 `gh auth login` 直接报 escape-sequence error 死掉。
#[test]
fn suppresses_a_query_reply_while_the_tty_echoes() {
    let (service, _temp_dir) = terminal_service_for_test();
    let writes = Arc::new(Mutex::new(Vec::new()));
    install_recording_session_with_echo(
        &service,
        "echo-on",
        writes.clone(),
        None,
        None,
        Some(true),
    );

    service
        .write_reply("echo-on", "\u{1b}[1;1R")
        .expect("write_reply");

    assert!(
        writes.lock().expect("writes").is_empty(),
        "回显开着时代答回复必须被抑制"
    );
}

/// ECHO 开而 ICANON 关时程序**读得到**回复（实测 slave 侧拿到完整 `\x1b[1;1R`），
/// 那里抑制就是把它正等着的东西吞掉 —— 制造永久阻塞，比一串可见垃圾严重得多。
/// 判据因此是 ECHO && ICANON，由 `cooked_echo_enabled` 一并判定。
#[test]
fn still_writes_query_replies_when_echo_is_off_or_unknown() {
    for (label, echo) in [("echo-off", Some(false)), ("echo-unknown", None)] {
        let (service, _temp_dir) = terminal_service_for_test();
        let writes = Arc::new(Mutex::new(Vec::new()));
        install_recording_session_with_echo(&service, label, writes.clone(), None, None, echo);

        service
            .write_reply(label, "\u{1b}[1;1R")
            .expect("write_reply");

        // 判不出来就照写：拿"不知道"当"是"会把子进程等着的 CPR 吞掉、令其永久阻塞。
        assert!(
            !writes.lock().expect("writes").is_empty(),
            "{label}: 回复不该被抑制"
        );
    }
}

/// 用户按键**不受**回显判定影响——cooked 提示符下打字本来就该被回显。
#[test]
fn user_input_is_never_suppressed_by_echo() {
    let (service, _temp_dir) = terminal_service_for_test();
    let writes = Arc::new(Mutex::new(Vec::new()));
    install_recording_session_with_echo(&service, "typing", writes.clone(), None, None, Some(true));

    service.write("typing", "ls\r").expect("write");

    assert!(!writes.lock().expect("writes").is_empty());
}

/// `paste_ready` 只代表「观察到了 DECSET 2004」。Windows ConPTY 从不转发它，
/// TUI 启动早期也来不及宣告——而 dispatch_task 注入 prompt 正是最常见路径。
/// 那时把多行文本原样写下去，第一个换行就会把 composer 里停着的用户草稿提交出去。
#[test]
fn wraps_multiline_submit_for_a_tui_even_without_observed_paste_ready() {
    let (service, _temp_dir) = terminal_service_for_test();
    let writes = Arc::new(Mutex::new(Vec::new()));
    install_recording_session_full(
        &service,
        "agent",
        writes.clone(),
        None,
        None,
        None,
        CliTool::Claude,
    );

    service
        .submit_text_to_session("agent", "first line\nsecond line")
        .expect("submit");

    let joined = writes.lock().expect("writes").join("");
    assert!(joined.contains("\u{1b}[200~"), "未包括号粘贴：{joined:?}");
    assert!(joined.contains("\u{1b}[201~"), "缺结束标记：{joined:?}");
}

/// 纯 shell 期待的恰恰相反：多行就是多条命令，逐行执行才对。包上括号粘贴
/// 只会让它把 `[200~` 当字面输入。
#[test]
fn leaves_multiline_submit_raw_for_a_plain_shell() {
    let (service, _temp_dir) = terminal_service_for_test();
    let writes = Arc::new(Mutex::new(Vec::new()));
    install_recording_session_full(
        &service,
        "shell",
        writes.clone(),
        None,
        None,
        None,
        CliTool::None,
    );

    service
        .submit_text_to_session("shell", "echo a\necho b")
        .expect("submit");

    let joined = writes.lock().expect("writes").join("");
    assert!(
        !joined.contains("\u{1b}[200~"),
        "纯 shell 不该被包裹：{joined:?}"
    );
}

/// 单行没有这个问题——没有内嵌换行就不会提前提交，保持原行为避免多余标记。
#[test]
fn leaves_single_line_submit_raw_without_paste_ready() {
    let (service, _temp_dir) = terminal_service_for_test();
    let writes = Arc::new(Mutex::new(Vec::new()));
    install_recording_session_full(
        &service,
        "agent",
        writes.clone(),
        None,
        None,
        None,
        CliTool::Claude,
    );

    service
        .submit_text_to_session("agent", "just one line")
        .expect("submit");

    let joined = writes.lock().expect("writes").join("");
    assert!(
        !joined.contains("\u{1b}[200~"),
        "单行不该被包裹：{joined:?}"
    );
}

/// waitFor 参数的 schema 是 `Vec<String>`，客户端只能猜大小写——实测两个
/// 不同的 agent 第一次都发了 `"Idle"`。alias 让两种写法都过；序列化端
/// 必须保持 camelCase 不变（前端与 hook 通道都按它匹配）。
#[test]
fn session_status_accepts_both_cases_but_serializes_camel() {
    for (input, expected) in [
        ("\"idle\"", SessionStatus::Idle),
        ("\"Idle\"", SessionStatus::Idle),
        ("\"waitingInput\"", SessionStatus::WaitingInput),
        ("\"WaitingInput\"", SessionStatus::WaitingInput),
        ("\"toolRunning\"", SessionStatus::ToolRunning),
        ("\"ToolRunning\"", SessionStatus::ToolRunning),
        ("\"active\"", SessionStatus::Active),
        ("\"Active\"", SessionStatus::Active),
    ] {
        let parsed: SessionStatus = serde_json::from_str(input).unwrap();
        assert_eq!(parsed, expected, "input {input}");
    }
    assert_eq!(
        serde_json::to_string(&SessionStatus::WaitingInput).unwrap(),
        "\"waitingInput\""
    );
    assert_eq!(
        serde_json::to_string(&SessionStatus::Active).unwrap(),
        "\"active\""
    );
}
use crate::models::shared_mcp::{BridgeMode, SharedMcpServerConfig};
use crate::services::{ProjectCliHooksService, ProviderService, SettingsService};
use crate::utils::orchestrator_manifest::ORCHESTRATOR_MANIFEST_FILE;
use crate::utils::AppPaths;
use std::io;

#[test]
fn create_session_outcome_exposes_provider_default_model() {
    let provider = Provider {
        id: "anthropic-proxy".to_string(),
        name: "Anthropic Proxy".to_string(),
        provider_type: ProviderType::Anthropic,
        api_key: Some("test-secret".to_string()),
        base_url: Some("https://example.test".to_string()),
        region: None,
        project_id: None,
        aws_profile: None,
        config_dir: None,
        models: vec![ProviderModel {
            id: "provider-default".to_string(),
            label: None,
            default_effort: None,
            context_window_tokens: Some(200_000),
            context_size: None,
            hidden: false,
        }],
        default_model_id: Some("provider-default".to_string()),
        codex_wire_api: None,
        is_default: true,
        ..Provider::default()
    };
    let provider_plan = resolve_provider_plan(
        ProviderResolutionInput {
            cli_tool: CliTool::Claude,
            selection: LaunchProviderSelection::Inherit,
            requested_provider_id: None,
            requested_model_id: None,
            profile_provider_id: None,
            profile_model_id: None,
            workspace_provider_id: None,
            requested_account_id: None,
            profile_account_id: None,
            workspace_account_id: None,
            default_provider_id: Some("anthropic-proxy"),
            adapter_options: None,
        },
        &[ProviderService::normalize_legacy_provider(provider).expect("normalize provider")],
        &CliToolRegistry::with_builtin_adapters(),
    )
    .expect("resolve provider default model");

    let outcome = create_session_outcome("session-1".to_string(), false, &provider_plan);

    assert_eq!(
        outcome.resolved_model_id.as_deref(),
        Some("provider-default")
    );
}

pub(super) fn pi_rpc_test_service() -> (Arc<TerminalService>, tempfile::TempDir) {
    pi_rpc_test_service_with_secrets(None)
}

/// `secrets` 为 `None` = 没有钥匙串（密钥留在文件里）；给一个内存存储 = 钥匙串可用。
fn pi_rpc_test_service_with_secrets(
    secrets: Option<Arc<crate::services::ProviderSecretStore>>,
) -> (Arc<TerminalService>, tempfile::TempDir) {
    let temp_dir = tempfile::tempdir().expect("temp dir");
    let app_paths = Arc::new(AppPaths::new(Some(
        temp_dir.path().to_string_lossy().to_string(),
    )));
    let settings_service = Arc::new(SettingsService::new_with_config_path(
        temp_dir.path().join("config.toml"),
    ));
    let mut settings = settings_service.get_settings();
    settings.cli_launchers.overrides.insert(
        "pi".to_string(),
        CliLauncherOverride {
            command: "pi-test".to_string(),
        },
    );
    settings_service
        .update_settings(settings)
        .expect("configure Pi test launcher");
    let registry = Arc::new(CliToolRegistry::with_builtin_adapters());
    let provider_service = match secrets {
        Some(store) => ProviderService::with_secret_store(app_paths.providers_path(), store),
        None => ProviderService::new(app_paths.providers_path()),
    };
    let service = Arc::new(TerminalService::new(
        settings_service,
        Arc::new(provider_service),
        app_paths,
        registry.clone(),
        Arc::new(ProjectCliHooksService::new(registry)),
        Arc::new(SshCredentialService::new_memory()),
    ));
    (service, temp_dir)
}

fn two_account_openai_provider() -> Provider {
    use crate::models::provider::{AccountKind, ProviderAccount, ProviderEnvVar};
    let account = |id: &str, secret: &str| ProviderAccount {
        id: id.to_string(),
        name: id.to_string(),
        kind: AccountKind::ApiKey,
        secret: Some(secret.to_string()),
        ..ProviderAccount::default()
    };
    Provider {
        id: "openai-pi".to_string(),
        name: "OpenAI for Pi".to_string(),
        provider_type: ProviderType::OpenAI,
        models: vec![ProviderModel {
            id: "gpt-5-test".to_string(),
            label: None,
            default_effort: None,
            context_window_tokens: None,
            context_size: None,
            hidden: false,
        }],
        default_model_id: Some("gpt-5-test".to_string()),
        accounts: vec![
            account("work", "sk-work-key"),
            account("home", "sk-home-key"),
        ],
        default_account_id: Some("home".to_string()),
        env: vec![ProviderEnvVar {
            name: "MY_CUSTOM_FLAG".to_string(),
            value: Some("on".to_string()),
            ..ProviderEnvVar::default()
        }],
        ..Provider::default()
    }
}

fn managed_pi_request(project_path: &std::path::Path) -> CreateSessionRequest {
    let mut request = pi_rpc_request(project_path);
    request.provider_selection = LaunchProviderSelection::Explicit;
    request.provider_id = Some("openai-pi".to_string());
    request.model_id = None;
    request.adapter_options = Some(HashMap::from([(
        "piTransport".to_string(),
        serde_json::json!("rpc"),
    )]));
    request
}

#[test]
fn launch_uses_the_requested_account_and_the_default_account_otherwise() {
    let (service, temp_dir) = pi_rpc_test_service();
    service
        .provider_service
        .add_provider(two_account_openai_provider())
        .expect("add provider with two accounts");
    let mut request = managed_pi_request(temp_dir.path());

    // 不指定账号：默认账号。
    let spec = service
        .build_pi_rpc_launch_spec(&request)
        .expect("launch with the default account");
    assert_eq!(
        spec.env.get("OPENAI_API_KEY").map(String::as_str),
        Some("sk-home-key")
    );
    // 用户填的环境变量确实带进了这次启动。
    assert_eq!(
        spec.env.get("MY_CUSTOM_FLAG").map(String::as_str),
        Some("on")
    );

    // 指定账号：各用各的密钥。
    request.provider_account_id = Some("work".to_string());
    let spec = service
        .build_pi_rpc_launch_spec(&request)
        .expect("launch with the requested account");
    assert_eq!(
        spec.env.get("OPENAI_API_KEY").map(String::as_str),
        Some("sk-work-key")
    );
    assert!(!spec.env.values().any(|value| value == "sk-home-key"));

    // 指定了不存在的账号：明确报错。
    request.provider_account_id = Some("gone".to_string());
    let error = service.build_pi_rpc_launch_spec(&request).unwrap_err();
    assert_eq!(error.code(), Some("PROVIDER_ACCOUNT_NOT_FOUND"));
}

/// 登录账号的目录是本机路径：WSL / SSH 会话直接拒绝并给出明确的错误，
/// 不会把 `CODEX_HOME=<本机路径>` 带到那一侧。拒绝发生在创建 PTY 之前。
#[test]
fn login_account_launch_is_rejected_for_wsl_and_ssh_sessions() {
    use crate::models::provider::{AccountKind, ProviderAccount};
    use crate::services::TerminalBackend;

    let (service, temp_dir) = pi_rpc_test_service();
    let account_dir = temp_dir.path().join("login-accounts").join("codex-abc");
    std::fs::create_dir_all(&account_dir).expect("account dir");
    let mut provider = two_account_openai_provider();
    provider.accounts.push(ProviderAccount {
        id: "codex-abc".to_string(),
        name: "第二个号".to_string(),
        kind: AccountKind::Login,
        cli_tool: Some("codex".to_string()),
        config_dir: Some(account_dir.to_string_lossy().into_owned()),
        ..ProviderAccount::default()
    });
    service
        .provider_service
        .add_provider(provider)
        .expect("add provider with a login account");

    let mut request = pi_rpc_request(temp_dir.path());
    request.cli_tool = CliTool::Codex;
    request.adapter_options = None;
    request.provider_selection = LaunchProviderSelection::Explicit;
    request.provider_id = Some("openai-pi".to_string());
    request.provider_account_id = Some("codex-abc".to_string());

    let mut wsl_request = request.clone();
    wsl_request.wsl = Some(crate::models::WslLaunchInfo {
        remote_path: "/home/u/project".to_string(),
        workspace_remote_path: None,
        distro: Some("Ubuntu".to_string()),
    });
    let error = TerminalBackend::create_session(service.as_ref(), wsl_request).unwrap_err();
    // WSL 只在 Windows 上存在；别的平台在更早的地方就拒绝了 WSL 本身
    // （登录账号 + WSL 的规则本身由 provider_resolver 的测试在所有平台上覆盖）。
    let expected = if cfg!(windows) {
        "PROVIDER_LOGIN_ACCOUNT_LOCAL_ONLY"
    } else {
        "WSL_UNSUPPORTED"
    };
    assert_eq!(error.code(), Some(expected));
    assert!(!error.to_string().contains(&*account_dir.to_string_lossy()));

    let mut ssh_request = request;
    ssh_request.ssh = Some(
        serde_json::from_value(serde_json::json!({
            "host": "example.test",
            "port": 22,
            "remotePath": "/srv/project"
        }))
        .expect("ssh connection info"),
    );
    let error = TerminalBackend::create_session(service.as_ref(), ssh_request).unwrap_err();
    assert_eq!(error.code(), Some("PROVIDER_LOGIN_ACCOUNT_LOCAL_ONLY"));
    assert!(service.session_output_ids().is_empty());
}

#[test]
fn launch_secret_entries_cover_exactly_the_account_this_launch_uses() {
    let secrets = Arc::new(crate::services::ProviderSecretStore::memory());
    let (service, temp_dir) = pi_rpc_test_service_with_secrets(Some(secrets));
    service
        .provider_service
        .add_provider(two_account_openai_provider())
        .expect("add provider with two accounts");
    let mut request = managed_pi_request(temp_dir.path());

    // 主程序在把请求发给 daemon 前调用：只读出这次启动要用的那一条。
    let entries = service
        .launch_provider_secret_entries(&request)
        .expect("resolve launch secrets")
        .expect("managed launch");
    assert_eq!(
        entries,
        HashMap::from([(
            crate::services::account_secret_key("openai-pi", "home"),
            "sk-home-key".to_string()
        )])
    );

    request.provider_account_id = Some("work".to_string());
    let entries = service
        .launch_provider_secret_entries(&request)
        .expect("resolve launch secrets")
        .expect("managed launch");
    assert_eq!(
        entries.get(&crate::services::account_secret_key("openai-pi", "work")),
        Some(&"sk-work-key".to_string())
    );
    assert_eq!(entries.len(), 1);

    // 原生启动没有要推的东西。
    request.provider_selection = LaunchProviderSelection::None;
    assert!(service
        .launch_provider_secret_entries(&request)
        .expect("resolve launch secrets")
        .is_none());
}

pub(super) fn pi_rpc_request(project_path: &std::path::Path) -> CreateSessionRequest {
    CreateSessionRequest {
        launch_id: Some("launch-pi-rpc".to_string()),
        launch_cwd: None,
        project_path: project_path.to_string_lossy().to_string(),
        cols: 120,
        rows: 32,
        workspace_name: None,
        provider_id: None,
        provider_account_id: None,
        model_id: None,
        provider_selection: LaunchProviderSelection::None,
        launch_profile_id: None,
        workspace_path: None,
        workspace_snapshot_id: None,
        origin_layout_id: None,
        origin_tab_id: None,
        origin_terminal_pane_id: None,
        expected_saved_session_id: None,
        launch_claude: false,
        cli_tool: CliTool::Pi,
        resume_id: None,
        skip_mcp: false,
        append_system_prompt: Some("Use the project conventions.".to_string()),
        initial_prompt: Some("Do not put this in argv.".to_string()),
        yolo_mode: Some(true),
        adapter_options: Some(HashMap::from([
            ("piTransport".to_string(), serde_json::json!("rpc")),
            (
                "piNativeProvider".to_string(),
                serde_json::json!("anthropic"),
            ),
            (
                "piNativeModel".to_string(),
                serde_json::json!("claude-sonnet"),
            ),
            ("piProjectTrust".to_string(), serde_json::json!("approve")),
            ("piSessionName".to_string(), serde_json::json!("RPC test")),
        ])),
        extra_env: None,
        ssh: None,
        wsl: None,
        extra_mcp_servers: Vec::new(),
    }
}

#[test]
fn pi_rpc_launch_spec_uses_adapter_resolution_without_prompt_in_argv() {
    let (service, temp_dir) = pi_rpc_test_service();
    let request = pi_rpc_request(temp_dir.path());

    let spec = service
        .build_pi_rpc_launch_spec(&request)
        .expect("build local Pi RPC launch spec");

    assert_eq!(spec.command, "pi-test");
    assert_eq!(spec.cwd, temp_dir.path().to_string_lossy());
    assert_eq!(
        spec.args,
        vec![
            "--mode",
            "rpc",
            "--provider",
            "anthropic",
            "--model",
            "claude-sonnet",
            "--append-system-prompt",
            "Use the project conventions.",
            "--name",
            "RPC test",
            "--approve",
        ]
    );
    assert!(!spec
        .args
        .iter()
        .any(|arg| arg.contains("Do not put this in argv.")));
    assert_eq!(
        spec.env.get("CC_PANES_LAUNCH_ID").map(String::as_str),
        Some("launch-pi-rpc")
    );
    assert!(!spec.args.iter().any(|arg| arg == "--api-key"));
    assert!(spec.managed_state_cleanup.is_none());
}

#[test]
fn pi_rpc_launch_spec_injects_managed_credentials_only_into_environment() {
    let (service, temp_dir) = pi_rpc_test_service();
    service
        .provider_service
        .add_provider(Provider {
            id: "openai-pi".to_string(),
            name: "OpenAI for Pi".to_string(),
            provider_type: ProviderType::OpenAI,
            api_key: Some("test-managed-secret".to_string()),
            base_url: None,
            region: None,
            project_id: None,
            aws_profile: None,
            config_dir: None,
            models: vec![ProviderModel {
                id: "gpt-5-test".to_string(),
                label: None,
                default_effort: None,
                context_window_tokens: None,
                context_size: None,
                hidden: false,
            }],
            default_model_id: Some("gpt-5-test".to_string()),
            codex_wire_api: None,
            is_default: false,
            ..Provider::default()
        })
        .expect("add managed provider");
    let mut request = pi_rpc_request(temp_dir.path());
    request.provider_selection = LaunchProviderSelection::Explicit;
    request.provider_id = Some("openai-pi".to_string());
    request.model_id = None;
    request.adapter_options = Some(HashMap::from([(
        "piTransport".to_string(),
        serde_json::json!("rpc"),
    )]));
    request.extra_env = Some(HashMap::from([
        ("CODEX_API_KEY".to_string(), "wrong-extra-key".to_string()),
        (
            "OPENAI_BASE_URL".to_string(),
            "https://wrong-extra-endpoint.example/v1".to_string(),
        ),
        ("OPENAI_API_KEY".to_string(), "wrong-extra-key".to_string()),
    ]));

    let spec = service
        .build_pi_rpc_launch_spec(&request)
        .expect("build managed Pi RPC launch spec");

    assert!(spec
        .args
        .windows(2)
        .any(|pair| pair == ["--provider", "openai"]));
    assert!(spec
        .args
        .windows(2)
        .any(|pair| pair == ["--model", "gpt-5-test"]));
    assert_eq!(
        spec.env.get("OPENAI_API_KEY").map(String::as_str),
        Some("test-managed-secret")
    );
    assert!(!spec.env.contains_key("CODEX_API_KEY"));
    assert!(!spec.env.contains_key("OPENAI_BASE_URL"));
    assert!(spec.env_remove.iter().any(|key| key == "OPENAI_API_KEY"));
    assert!(!spec
        .args
        .iter()
        .any(|arg| arg.contains("test-managed-secret")));
    assert!(spec.managed_state_cleanup.is_some());
}

#[test]
fn pi_rpc_launch_publishes_explicit_skills_to_the_managed_agent_root() {
    let (service, temp_dir) = pi_rpc_test_service();
    let templates_dir = temp_dir
        .path()
        .join("resource")
        .join("resources")
        .join("claude-bundle")
        .join("default-skills");
    std::fs::create_dir_all(&templates_dir).expect("create Pi skill templates");
    std::fs::write(
        templates_dir.join("manifest.json"),
        r#"{
                "schemaVersion": 2,
                "namespace": "ccpanes",
                "skills": [{
                    "name": "pi-check",
                    "file": "pi-check.md",
                    "delivery": {
                        "portable": true,
                        "modes": ["piSkill"],
                        "requiresCcpanesMcp": false
                    }
                }]
            }"#,
    )
    .expect("write Pi skill manifest");
    std::fs::write(
        templates_dir.join("pi-check.md"),
        "---\nname: ccpanes-pi-check\ndescription: Verify managed Pi Skill publication.\n---\n# Pi check\n",
    )
    .expect("write Pi skill template");
    service.set_sidecar_resource_dir(temp_dir.path().join("resource"));
    service
        .provider_service
        .add_provider(Provider {
            id: "openai-pi".to_string(),
            name: "OpenAI for Pi".to_string(),
            provider_type: ProviderType::OpenAI,
            api_key: Some("test-managed-secret".to_string()),
            base_url: None,
            region: None,
            project_id: None,
            aws_profile: None,
            config_dir: None,
            models: vec![ProviderModel {
                id: "gpt-5-test".to_string(),
                label: None,
                default_effort: None,
                context_window_tokens: None,
                context_size: None,
                hidden: false,
            }],
            default_model_id: Some("gpt-5-test".to_string()),
            codex_wire_api: None,
            is_default: false,
            ..Provider::default()
        })
        .expect("add managed provider");
    let mut request = pi_rpc_request(temp_dir.path());
    request.provider_selection = LaunchProviderSelection::Explicit;
    request.provider_id = Some("openai-pi".to_string());
    request.adapter_options = Some(HashMap::from([(
        "piTransport".to_string(),
        serde_json::json!("rpc"),
    )]));

    let spec = service
        .build_pi_rpc_launch_spec(&request)
        .expect("build managed Pi RPC launch spec");
    let agent_root = spec
        .env
        .get(cc_cli_adapters::PI_CODING_AGENT_DIR_ENV)
        .expect("managed Pi agent root");

    assert_eq!(
        std::path::PathBuf::from(agent_root),
        cc_cli_adapters::pi_managed_state_dir(temp_dir.path(), "launch-pi-rpc")
    );
    assert!(std::path::Path::new(agent_root)
        .join("skills")
        .join("ccpanes-pi-check")
        .join("SKILL.md")
        .is_file());
}

#[test]
fn pi_rpc_rejects_non_local_and_pty_transports() {
    let (service, temp_dir) = pi_rpc_test_service();
    let mut wsl_request = pi_rpc_request(temp_dir.path());
    wsl_request.wsl = Some(WslLaunchInfo {
        remote_path: "/workspace/pi".to_string(),
        workspace_remote_path: None,
        distro: Some("Ubuntu".to_string()),
    });
    let error = service
        .build_pi_rpc_launch_spec(&wsl_request)
        .expect_err("WSL RPC must be rejected explicitly");
    assert_eq!(error.code(), Some("PI_RPC_LOCAL_ONLY"));

    let mut pty_request = pi_rpc_request(temp_dir.path());
    pty_request.adapter_options = Some(HashMap::from([(
        "piTransport".to_string(),
        serde_json::json!("rpc"),
    )]));
    let error =
        match <TerminalService as crate::services::TerminalBackend>::create_session_with_outcome(
            service.as_ref(),
            pty_request,
        ) {
            Ok(_) => panic!("Pi RPC transport must not start a PTY session"),
            Err(error) => error,
        };
    assert_eq!(error.code(), Some("PI_RPC_PTY_UNSUPPORTED"));
}

fn minimal_profile() -> LaunchProfile {
    serde_json::from_value(serde_json::json!({
        "id": "p1",
        "name": "p1",
        "createdAt": "2026-01-01T00:00:00Z",
        "updatedAt": "2026-01-01T00:00:00Z"
    }))
    .unwrap()
}

#[test]
fn skill_mount_paths_include_workspace_root_unless_profile_opts_out() {
    let temp = tempfile::tempdir().unwrap();
    let builtin = temp.path().join("builtin");
    let workspace = temp.path().join("ws-skills");
    std::fs::create_dir_all(&builtin).unwrap();
    std::fs::create_dir_all(&workspace).unwrap();

    let paths = skill_mount_paths_for_profile(None, &builtin, Some(&workspace));
    assert_eq!(paths.len(), 2);
    assert!(paths[1].ends_with("ws-skills"));

    let mut profile = minimal_profile();
    profile.skill_policy.include_workspace_skills = false;
    let paths = skill_mount_paths_for_profile(Some(&profile), &builtin, Some(&workspace));
    assert_eq!(paths.len(), 1);

    profile.skill_policy.mode = LaunchProfileSkillMode::Disabled;
    assert!(skill_mount_paths_for_profile(Some(&profile), &builtin, Some(&workspace)).is_empty());

    // 目录不存在不挂
    let missing = temp.path().join("nope");
    assert_eq!(
        skill_mount_paths_for_profile(None, &builtin, Some(&missing)).len(),
        1
    );
}

#[test]
fn skill_mount_paths_mount_builtin_subset_per_profile_selection() {
    let temp = tempfile::tempdir().unwrap();
    let builtin = temp.path().join("skills").join("builtin");
    std::fs::create_dir_all(builtin.join(".claude-plugin")).unwrap();
    std::fs::write(builtin.join(".claude-plugin/plugin.json"), "{}").unwrap();
    for name in ["ccpanes-launch-task", "ccpanes-admin"] {
        let dir = builtin.join("skills").join(name);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("SKILL.md"), name).unwrap();
    }
    let builtin_str = builtin.to_string_lossy().into_owned();

    // core 模式、没有关掉任何内置技能 → 原目录
    let mut profile = minimal_profile();
    assert_eq!(
        skill_mount_paths_for_profile(Some(&profile), &builtin, None),
        vec![builtin_str.clone()]
    );

    // core 模式关掉一个 → 子集目录，只含剩下的技能
    profile.skill_policy.disabled_skill_ids = vec!["builtin:ccpanes-admin".into()];
    let paths = skill_mount_paths_for_profile(Some(&profile), &builtin, None);
    assert_eq!(paths.len(), 1);
    let subset = std::path::PathBuf::from(&paths[0]);
    assert!(subset.starts_with(temp.path().join("skills").join("builtin-sets")));
    assert!(subset.join("skills/ccpanes-launch-task/SKILL.md").is_file());
    assert!(!subset.join("skills/ccpanes-admin").exists());
    assert!(subset.join(".claude-plugin/plugin.json").is_file());

    // custom 模式一个内置技能都没选 → 不挂内置目录
    profile.skill_policy.mode = LaunchProfileSkillMode::Custom;
    profile.skill_policy.enabled_skill_ids = vec!["user:mine".into()];
    assert!(skill_mount_paths_for_profile(Some(&profile), &builtin, None).is_empty());

    // custom 模式选全了 → 原目录
    profile.skill_policy.enabled_skill_ids = vec![
        "builtin:ccpanes-launch-task".into(),
        "builtin:ccpanes-admin".into(),
    ];
    assert_eq!(
        skill_mount_paths_for_profile(Some(&profile), &builtin, None),
        vec![builtin_str]
    );
}

#[test]
fn workspace_skill_prompt_inlines_skills_and_respects_policy() {
    let skill = crate::services::ProjectSkillContent {
        skill: crate::services::ProjectSkill {
            id: "workspace::review".into(),
            name: "review".into(),
            description: Some("Review PRs".into()),
            root: "workspace".into(),
            rel_dir: "review".into(),
            dir_path: "D:/data/workspaces/alpha/skills/skills/review".into(),
            skill_md_path: String::new(),
            file_count: 1,
            has_scripts: false,
            consumers: vec![],
        },
        content: "---\nname: review\n---\nBe strict.".into(),
        files: vec!["SKILL.md".into()],
    };
    let prompt = workspace_skill_session_prompt(None, std::slice::from_ref(&skill)).unwrap();
    assert!(prompt.starts_with("<ccpanes-workspace-skills>"));
    assert!(prompt.contains("## review"));
    assert!(prompt.contains("Review PRs"));
    assert!(prompt.contains("Skill directory: D:/data/workspaces/alpha/skills/skills/review"));
    assert!(prompt.contains("Be strict."));

    assert!(workspace_skill_session_prompt(None, &[]).is_none());
    let mut profile = minimal_profile();
    profile.skill_policy.include_workspace_skills = false;
    assert!(workspace_skill_session_prompt(Some(&profile), std::slice::from_ref(&skill)).is_none());
}

#[test]
fn portable_bundled_skills_fall_back_to_session_prompt_only_when_mounts_are_not_consumed() {
    let registry = CliToolRegistry::with_builtin_adapters();
    let fallback = |cli_tool, runtime| {
        uses_portable_skill_session_prompt_fallback(&registry, cli_tool, runtime)
    };

    // docs/110 批 1：本机消费了挂载的 CLI 一律不回退（否则同一技能出现两遍），
    // 包括此前被 PiSkill 压掉回退、现在改走 `--skill` 的 pi。
    for cli_tool in [
        CliTool::Claude,
        CliTool::Codex,
        CliTool::Grok,
        CliTool::Opencode,
        CliTool::Pi,
        CliTool::Omp,
        CliTool::Kimi,
        CliTool::Cursor,
        CliTool::Antigravity,
        CliTool::Freehand,
        // 没有挂载也没有提示词通道：什么都送不到（如实标 None）
        CliTool::Jcode,
        CliTool::Gemini,
        CliTool::None,
    ] {
        assert!(
            !fallback(cli_tool, "local"),
            "{cli_tool:?} should not use the session-prompt fallback locally"
        );
    }
    // WSL / SSH 不经 adapter、不传挂载：有提示词通道的仍走回退。
    assert!(fallback(CliTool::Grok, "wsl"));
    assert!(fallback(CliTool::Grok, "ssh"));
    assert!(!fallback(CliTool::Claude, "wsl"));
    assert!(!fallback(CliTool::Codex, "wsl"));
    // agy 的提示词通道（staging 里的 SessionStart hook）只在本机：WSL / SSH 回退了也送不到
    assert!(!fallback(CliTool::Antigravity, "wsl"));
    assert!(!fallback(CliTool::Antigravity, "ssh"));
}

#[test]
fn session_only_adapter_receives_selected_portable_bundled_skills() {
    let (service, temp_dir) =
        terminal_service_for_test_with_registry(Arc::new(CliToolRegistry::with_builtin_adapters()));
    let resource_dir = temp_dir.path().join("resource");
    let templates_dir = resource_dir
        .join("resources")
        .join("claude-bundle")
        .join("default-skills");
    std::fs::create_dir_all(&templates_dir).unwrap();
    std::fs::write(
        templates_dir.join("manifest.json"),
        r#"{
                "schemaVersion": 2,
                "namespace": "ccpanes",
                "skills": [{
                    "name": "dispatch-task",
                    "file": "dispatch-task.md",
                    "delivery": {
                        "portable": true,
                        "modes": ["sessionPrompt"],
                        "requiresCcpanesMcp": true
                    }
                }]
            }"#,
    )
    .unwrap();
    std::fs::write(
        templates_dir.join("dispatch-task.md"),
        "---\nname: ccpanes-dispatch-task\n---\n# Dispatch\nUse the shared protocol.",
    )
    .unwrap();
    service.set_sidecar_resource_dir(resource_dir);

    // Grok 本机消费挂载（1.0.x 链接进 .grok/skills，旧版 --plugin-dir），只在 WSL 这种不经 adapter 的运行时回退。
    let prompt = service
        .portable_bundled_skill_prompt(CliTool::Grok, "wsl", None, true)
        .expect("Grok over WSL should receive the session-prompt fallback");
    assert!(prompt.contains("## ccpanes-dispatch-task\n# Dispatch"));
    assert!(service
        .portable_bundled_skill_prompt(CliTool::Grok, "wsl", None, false)
        .is_none());
    assert!(service
        .portable_bundled_skill_prompt(CliTool::Grok, "local", None, true)
        .is_none());
    assert!(service
        .portable_bundled_skill_prompt(CliTool::Codex, "local", None, true)
        .is_none());
}

/// 测试用：按 CLI 取内置适配器拼远端命令。
#[allow(clippy::too_many_arguments)]
fn ssh_remote_command(
    ssh: &SshConnectionInfo,
    cli_tool: CliTool,
    provider_env: &HashMap<String, String>,
    provider: Option<&CliProvider>,
    yolo_mode: bool,
    session_env: &HashMap<String, String>,
    secrets_out_of_band: bool,
    adapter_options: &HashMap<String, serde_json::Value>,
) -> (String, Vec<(String, String)>) {
    let registry = CliToolRegistry::with_builtin_adapters();
    TerminalService::build_ssh_remote_command(
        "ssh-test",
        ssh,
        registry
            .get(cli_tool.as_id())
            .map(|adapter| adapter.as_ref()),
        provider_env,
        provider,
        yolo_mode,
        session_env,
        secrets_out_of_band,
        adapter_options,
    )
    .unwrap()
}

fn ssh_home_target() -> SshConnectionInfo {
    SshConnectionInfo {
        host: "example.com".to_string(),
        port: 22,
        user: Some("dev".to_string()),
        remote_path: "~".to_string(),
        identity_file: None,
        machine_id: None,
        auth_method: None,
    }
}

/// 远端命令逐个 CLI 写明：(CLI, 普通, YOLO)。可执行名是裸名，不是工具 id。
#[test]
fn ssh_remote_command_applies_yolo_and_codex_semantics() {
    let rows = [
        (CliTool::None, "exec $SHELL -l", "exec $SHELL -l"),
        (
            CliTool::Claude,
            "exec claude",
            "exec claude '--dangerously-skip-permissions'",
        ),
        // 非 YOLO 用 --full-auto；YOLO 换成 bypass（已蕴含 full-auto，故有意不叠加）
        (
            CliTool::Codex,
            "exec codex '--full-auto'",
            "exec codex '--dangerously-bypass-approvals-and-sandbox'",
        ),
        (
            CliTool::Gemini,
            "exec gemini",
            "exec gemini '--approval-mode=yolo'",
        ),
        (CliTool::Kimi, "exec kimi", "exec kimi '--yolo'"),
        (
            CliTool::Cursor,
            "exec cursor-agent",
            "exec cursor-agent '--force'",
        ),
        // YOLO 靠本机写的会话配置实现，SSH 送不过去：不带参数，由 launch_args 上报已丢弃
        (CliTool::Opencode, "exec opencode", "exec opencode"),
        (CliTool::Grok, "exec grok", "exec grok '--always-approve'"),
        (
            CliTool::Antigravity,
            "exec agy",
            "exec agy '--dangerously-skip-permissions'",
        ),
        (
            CliTool::Jcode,
            "exec jcode '--no-update'",
            "exec jcode '--no-update'",
        ),
        (CliTool::Kiro, "exec kiro-cli", "exec kiro-cli"),
        (CliTool::Fx, "exec fx", "exec fx"),
        (CliTool::Muse, "exec muse", "exec muse"),
        (CliTool::Freehand, "exec freehand", "exec freehand"),
    ];
    let none = HashMap::new();
    for (cli_tool, plain, yolo) in rows {
        for (yolo_mode, expected) in [(false, plain), (true, yolo)] {
            let (command, _) = ssh_remote_command(
                &ssh_home_target(),
                cli_tool,
                &HashMap::new(),
                None,
                yolo_mode,
                &HashMap::new(),
                true,
                &none,
            );
            assert_eq!(command, expected, "{cli_tool:?} yolo={yolo_mode}");
        }
    }
}

/// 托管 Codex 经 SSH：密钥只在带外环境里，参数里只有变量名。
#[test]
fn ssh_managed_codex_keeps_the_key_out_of_the_command() {
    let provider = CliProvider {
        id: "relay".to_string(),
        name: "Relay".to_string(),
        provider_type: "open_ai".to_string(),
        api_key: Some("sk-ssh-secret".to_string()),
        base_url: Some("https://relay.example/v1".to_string()),
        ..Default::default()
    };
    let (command, secrets) = ssh_remote_command(
        &ssh_home_target(),
        CliTool::Codex,
        &HashMap::new(),
        Some(&provider),
        true,
        &HashMap::new(),
        true,
        &HashMap::new(),
    );
    assert!(!command.contains("sk-ssh-secret"), "{command}");
    assert!(command.contains("https://relay.example/v1"), "{command}");
    assert_eq!(secrets.len(), 1);
    assert_eq!(secrets[0].1, "sk-ssh-secret");
    assert!(command.contains(&secrets[0].0), "{command}");
}

/// SSH 没接上的选项不进远端命令，但会出现在上报清单里。
#[test]
fn ssh_reports_options_it_does_not_forward() {
    let options = HashMap::from([
        ("effort".to_string(), serde_json::json!("high")),
        ("extraArgs".to_string(), serde_json::json!(["--foo"])),
    ]);
    let (command, _) = ssh_remote_command(
        &ssh_home_target(),
        CliTool::Grok,
        &HashMap::new(),
        None,
        false,
        &HashMap::new(),
        true,
        &options,
    );
    assert_eq!(command, "exec grok");
    let requested = LaunchArgsInput {
        resume_id: Some("res-1"),
        initial_prompt: Some("hello"),
        ..LaunchArgsInput::new(launch_args::LaunchRuntime::Ssh, "~", &options)
    };
    assert_eq!(
        requested.dropped(SSH_UNFORWARDED_OPTIONS),
        ["resume", "prompt", "effort", "extraArgs"]
    );
}

#[test]
fn should_issue_session_id_follows_adapter_capability() {
    let registry = CliToolRegistry::with_builtin_adapters();

    // claude / grok 声明支持发号；codex 走 OSC 捕获通道，不发号。
    assert!(TerminalService::should_issue_session_id(
        &registry,
        CliTool::Claude,
        "local",
        None
    ));
    assert!(TerminalService::should_issue_session_id(
        &registry,
        CliTool::Grok,
        "local",
        None
    ));
    assert!(!TerminalService::should_issue_session_id(
        &registry,
        CliTool::Codex,
        "local",
        None
    ));
    // resume 场景复用原 id，一律不发号。
    assert!(!TerminalService::should_issue_session_id(
        &registry,
        CliTool::Claude,
        "local",
        Some("existing-id")
    ));
    // 未注册的 CLI（None）不发号。
    assert!(!TerminalService::should_issue_session_id(
        &registry,
        CliTool::None,
        "local",
        None
    ));
    // SSH 远端命令不带预发 id（也不转发 resume）：发了只会在历史里留下恢复不了的 id。
    assert!(SSH_UNFORWARDED_OPTIONS.contains(&LaunchOption::Resume));
    for cli_tool in [CliTool::Claude, CliTool::Grok] {
        for (runtime_kind, issued) in [("local", true), ("wsl", true), ("ssh", false)] {
            assert_eq!(
                TerminalService::should_issue_session_id(&registry, cli_tool, runtime_kind, None),
                issued,
                "{cli_tool:?} {runtime_kind}"
            );
        }
    }
}

/// `echo` = 「真 cooked（ECHO && ICANON）」。`None` 表示无从判断——非 Unix /
/// SSH 通道就是这种，
/// 抑制逻辑此时必须放行，不能拿"不知道"当"回显开着"。
#[derive(Default)]
struct FakePtyProcess {
    echo: Option<bool>,
    kill_fails: bool,
}

impl PtyProcess for FakePtyProcess {
    fn resize(&self, _cols: u16, _rows: u16) -> Result<()> {
        Ok(())
    }

    fn pid(&self) -> u32 {
        1
    }

    fn wait(&self) -> Result<std::process::ExitStatus> {
        Err(anyhow!("fake process does not wait"))
    }

    fn kill(&self) -> Result<()> {
        if self.kill_fails {
            return Err(anyhow!("kill refused"));
        }
        Ok(())
    }

    fn cooked_echo_enabled(&self) -> Option<bool> {
        self.echo
    }
}

struct RecordingWriter {
    writes: Arc<Mutex<Vec<String>>>,
}

impl Write for RecordingWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.writes
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .push(String::from_utf8_lossy(buf).to_string());
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub(super) fn terminal_service_for_test() -> (Arc<TerminalService>, tempfile::TempDir) {
    terminal_service_for_test_with_registry(Arc::new(CliToolRegistry::new()))
}

fn terminal_service_for_test_with_registry(
    cli_registry: Arc<CliToolRegistry>,
) -> (Arc<TerminalService>, tempfile::TempDir) {
    let temp_dir = tempfile::tempdir().expect("temp dir");
    let app_paths = Arc::new(AppPaths::new(Some(
        temp_dir.path().to_string_lossy().to_string(),
    )));
    let service = Arc::new(TerminalService::new(
        Arc::new(SettingsService::new_with_config_path(
            app_paths.data_dir().join("config.toml"),
        )),
        Arc::new(ProviderService::new(app_paths.providers_path())),
        app_paths,
        cli_registry.clone(),
        Arc::new(ProjectCliHooksService::new(cli_registry)),
        Arc::new(SshCredentialService::new_memory()),
    ));
    (service, temp_dir)
}

#[test]
fn remote_mcp_support_matches_each_cli() {
    use crate::models::shared_mcp::SharedMcpRemote;
    let registry = CliToolRegistry::with_builtin_adapters();
    let profile = |cli: CliTool| registry.injection_profile(cli.as_id());
    let remote = |transport: &str, header: bool| SharedMcpRemote {
        url: "https://example.com/mcp".to_string(),
        transport: transport.to_string(),
        headers: if header {
            HashMap::from([("Authorization".to_string(), "x".to_string())])
        } else {
            HashMap::new()
        },
    };
    assert!(remote_mcp_supported(
        &remote("sse", true),
        &profile(CliTool::Claude),
        "local"
    ));
    assert!(remote_mcp_supported(
        &remote("http", true),
        &profile(CliTool::Codex),
        "local"
    ));
    assert!(!remote_mcp_supported(
        &remote("sse", false),
        &profile(CliTool::Codex),
        "local"
    ));
    // docs/110 批 2：jcode 放开 http，opencode 放开请求头（SSE 仍不支持）
    assert!(remote_mcp_supported(
        &remote("http", false),
        &profile(CliTool::Jcode),
        "local"
    ));
    assert!(remote_mcp_supported(
        &remote("http", true),
        &profile(CliTool::Opencode),
        "local"
    ));
    assert!(!remote_mcp_supported(
        &remote("sse", false),
        &profile(CliTool::Opencode),
        "local"
    ));
    assert!(remote_mcp_supported(
        &remote("http", false),
        &profile(CliTool::Opencode),
        "local"
    ));
    assert!(!remote_mcp_supported(
        &remote("http", true),
        &profile(CliTool::Claude),
        "wsl"
    ));
    assert!(remote_mcp_supported(
        &remote("http", false),
        &profile(CliTool::Claude),
        "wsl"
    ));
}

#[test]
fn effective_shared_mcp_urls_prefer_override_and_preserve_empty_state() {
    let (service, temp_dir) = terminal_service_for_test();
    let shared_paths = AppPaths::new(Some(temp_dir.path().to_string_lossy().to_string()));
    let shared_service = Arc::new(SharedMcpService::new(&shared_paths));
    service.set_shared_mcp_service(shared_service.clone());

    let fallback = service.resolve_effective_shared_mcp_urls(
        Some(shared_service.as_ref()),
        None,
        None,
        CliTool::Claude,
        "local",
        false,
    );
    assert!(
        fallback.is_empty(),
        "empty running map should be the fallback"
    );

    let pushed = HashMap::from([
        (
            "wechat".to_string(),
            "http://127.0.0.1:3100/mcp".to_string(),
        ),
        (
            "chrome".to_string(),
            "http://127.0.0.1:3106/mcp".to_string(),
        ),
    ]);
    service.set_shared_mcp_url_override(Some(pushed.clone()));
    assert_eq!(
        service.resolve_effective_shared_mcp_urls(
            Some(shared_service.as_ref()),
            None,
            None,
            CliTool::Claude,
            "local",
            false,
        ),
        pushed
    );

    service.set_shared_mcp_url_override(Some(HashMap::new()));
    assert!(service
        .resolve_effective_shared_mcp_urls(
            Some(shared_service.as_ref()),
            None,
            None,
            CliTool::Claude,
            "local",
            false,
        )
        .is_empty());
}

/// docs/113：hub 投递只在启动档选了 hub、MCP 没全关、CLI 描述支持且运行时为本机时生效。
#[test]
fn mcp_hub_applies_only_for_hub_delivery_on_supported_combinations() {
    let temp_dir = tempfile::tempdir().expect("temp dir");
    let profiles = LaunchProfileService::new(temp_dir.path().join("launch-profiles.json"));
    let make = |name: &str, mode, delivery| {
        profiles
            .create_profile(crate::models::launch_profile::LaunchProfileDraft {
                launch_commands: Default::default(),
                name: Some(name.to_string()),
                alias: None,
                description: None,
                provider_id: None,
                provider_account_id: None,
                model_id: None,
                adapter_options: HashMap::new(),
                target_tools: vec![],
                target_runtime: None,
                yolo_mode: false,
                mcp_policy: crate::models::launch_profile::LaunchProfileMcpPolicy {
                    mode,
                    delivery,
                    ..Default::default()
                },
                skill_policy: Default::default(),
                native_overrides: Default::default(),
                is_default: false,
            })
            .expect("create profile")
    };
    let hub = make("hub", LaunchProfileMcpMode::Default, McpDelivery::Hub);
    let direct = make("direct", LaunchProfileMcpMode::Default, McpDelivery::Direct);
    let off = make("off", LaunchProfileMcpMode::Disabled, McpDelivery::Hub);
    let registry = cc_cli_adapters::CliToolRegistry::with_builtin_adapters();
    let claude = registry.injection_profile("claude");
    let codex = registry.injection_profile("codex");
    let gemini = registry.injection_profile("gemini");

    assert!(launch_uses_mcp_hub(Some(&hub), &claude, "local"));
    assert!(launch_uses_mcp_hub(Some(&hub), &codex, "local"));
    assert!(!launch_uses_mcp_hub(Some(&hub), &claude, "wsl"));
    assert!(!launch_uses_mcp_hub(Some(&hub), &gemini, "local"));
    assert!(!launch_uses_mcp_hub(Some(&direct), &claude, "local"));
    assert!(!launch_uses_mcp_hub(Some(&off), &claude, "local"));
    assert!(!launch_uses_mcp_hub(None, &claude, "local"));
}

#[test]
fn effective_shared_mcp_urls_keep_profile_filtering_for_override() {
    let (service, temp_dir) = terminal_service_for_test();
    let profile_service = Arc::new(LaunchProfileService::new(
        temp_dir.path().join("launch-profiles.json"),
    ));
    let profile = profile_service
        .create_profile(crate::models::launch_profile::LaunchProfileDraft {
            launch_commands: Default::default(),
            name: Some("Disable one shared MCP".to_string()),
            alias: None,
            description: None,
            provider_id: None,
            provider_account_id: None,
            model_id: None,
            adapter_options: HashMap::new(),
            target_tools: vec!["claude".to_string()],
            target_runtime: None,
            yolo_mode: false,
            mcp_policy: crate::models::launch_profile::LaunchProfileMcpPolicy {
                disabled_server_ids: vec!["disabled".to_string()],
                ..Default::default()
            },
            skill_policy: Default::default(),
            native_overrides: Default::default(),
            is_default: false,
        })
        .expect("create launch profile");
    service.set_launch_profile_service(profile_service);
    service.set_shared_mcp_url_override(Some(HashMap::from([
        (
            "enabled-a".to_string(),
            "http://127.0.0.1:3100/mcp".to_string(),
        ),
        (
            "disabled".to_string(),
            "http://127.0.0.1:3101/mcp".to_string(),
        ),
        (
            "enabled-b".to_string(),
            "http://127.0.0.1:3102/mcp".to_string(),
        ),
    ])));

    let resolved = service.resolve_effective_shared_mcp_urls(
        None,
        Some(&profile.id),
        None,
        CliTool::Claude,
        "local",
        false,
    );
    assert_eq!(resolved.len(), 2);
    assert!(!resolved.contains_key("disabled"));
    assert!(resolved.contains_key("enabled-a"));
    assert!(resolved.contains_key("enabled-b"));
}

#[test]
fn kill_reason_serde_roundtrip_and_unknown_fallback() {
    assert_eq!(
        serde_json::to_string(&KillReason::OrphanReclaim).unwrap(),
        r#""orphan-reclaim""#
    );
    assert_eq!(
        serde_json::from_str::<KillReason>(r#""daemon-reaper""#).unwrap(),
        KillReason::DaemonReaper
    );
    // 未来新增的 reason 字符串必须落 Unknown 而不是反序列化失败
    assert_eq!(
        serde_json::from_str::<KillReason>(r#""provider-switch""#).unwrap(),
        KillReason::Unknown
    );

    assert_eq!(KillReason::parse(Some("mcp")), KillReason::Mcp);
    assert_eq!(KillReason::parse(Some("user-close")), KillReason::UserClose);
    assert_eq!(KillReason::parse(Some("bogus")), KillReason::Unknown);
    assert_eq!(KillReason::parse(None), KillReason::Unknown);
    assert_eq!(KillReason::OrphanReclaim.as_str(), "orphan-reclaim");
}

/// 合批规格模拟：与 `spawn_pty` 里的批量合并线程同构（16KB 阈值 / 超时 /
/// 断开三条刷出路径），返回每次 emit 的 `(data, end_seq)`。
///
/// 真身是 `spawn_pty` 内联的 `thread::spawn` 闭包，取不出来单测，故在这里
/// 锁规格，另配一条扫源码守卫盯住接线。
fn simulate_output_batching(chunks: Vec<(&str, Option<u64>)>) -> Vec<(String, Option<u64>)> {
    const BATCH_SIZE_THRESHOLD: usize = 16384;

    let mut emits = Vec::new();
    let mut batch = String::new();
    let mut batch_end_seq: Option<u64> = None;

    for (data, end_seq) in chunks {
        batch.push_str(data);
        batch_end_seq = end_seq;
        if batch.len() >= BATCH_SIZE_THRESHOLD {
            emits.push((std::mem::take(&mut batch), batch_end_seq.take()));
        }
    }
    // 收尾等价于 timeout / disconnected 两条路径
    if !batch.is_empty() {
        emits.push((std::mem::take(&mut batch), batch_end_seq.take()));
    }
    emits
}

/// 不变式：`batch_end_seq` 恒等于**批内最后一个 chunk** 的 end seq。
///
/// 这是「前端见到的任何 endSeq 必落 chunk 边界」的上游保证——checkpoint
/// 的 anchor 就锚在这个 seq 上。若合批取成了首个 chunk 的 seq（或不更新），
/// anchor 会指到批中段的字节位置：daemon 侧按 anchor 裁 delta 时要么少发
/// （画面缺一段）要么多发（重复渲染），且**只在一批装进多个 chunk 时**发生
/// ——低吞吐时一批一 chunk，测不出来，正好躲过日常使用。
#[test]
fn batch_end_seq_is_always_the_last_chunk_in_the_batch() {
    // 低吞吐：每个 chunk 各自成批，end seq 逐一对应
    let emits = simulate_output_batching(vec![("a", Some(1)), ("b", Some(2))]);
    assert_eq!(
        emits,
        vec![("ab".to_string(), Some(2))],
        "同批多 chunk 必须取最后一个 chunk 的 seq"
    );

    // 跨越 16KB 阈值：第一批在阈值处刷出，其 end seq 是让它越线的那个 chunk
    let big = "x".repeat(16384);
    let emits = simulate_output_batching(vec![
        ("head", Some(10)),
        (big.as_str(), Some(11)),
        ("tail", Some(12)),
    ]);
    assert_eq!(emits.len(), 2);
    assert_eq!(emits[0].1, Some(11), "阈值批的 seq 必须是越线的那个 chunk");
    assert_eq!(emits[1].1, Some(12), "残留批的 seq 是最后一个 chunk");
    assert_eq!(
        emits.iter().map(|(data, _)| data.len()).sum::<usize>(),
        "head".len() + big.len() + "tail".len(),
        "合批不得丢字节"
    );

    // 旧 daemon 不发 seq：末位为 None 时整批就是 None，不得回退到前一个
    // chunk 的 seq——那会让 anchor 指向本批没覆盖到的位置。
    let emits = simulate_output_batching(vec![("a", Some(1)), ("b", None)]);
    assert_eq!(emits, vec![("ab".to_string(), None)]);
}

/// 接线守卫：三条刷出路径都必须 `batch_end_seq.take()`。
/// 少 take 一处，下一批会带着上一批的 seq 发出（陈旧 anchor）。
#[test]
fn all_three_batch_flush_paths_take_the_batch_end_seq() {
    let batching = include_str!("terminal_service/output_batcher.rs")
        .split("let mut batch_end_seq: Option<u64> = None;")
        .nth(1)
        .expect("batching thread must exist");

    assert_eq!(
        batching.matches("batch_end_seq.take()").count(),
        3,
        "三条刷出路径（16KB 阈值 / 超时 / 断开）都必须 take，少一处就发陈旧 anchor"
    );
    assert_eq!(
        batching.matches("batch_end_seq = ").count(),
        2,
        "recv 与排空 try_recv 两处都必须更新为最新 chunk 的 seq"
    );
}

/// KillReason 穷举守卫（同 boundary_events 的 origin 表手法）。
///
/// `parse` 的 `_ => Unknown` 兜底会把**漏接的新变体**静默吞成 Unknown：
/// 加了变体、`as_str` 也写了，但忘了在 `parse` 加分支——kill 事件带着
/// 正确的字符串跨进程发出去，收端解析成 Unknown，前端于是按「来源不明」
/// 处理（该关的标签不关 / 该留的留不住），全程零报错。
/// 这张表逼着新增变体时同步两侧：往枚举加一项而不更表，穷举检查即失败。
#[test]
fn kill_reason_parse_and_as_str_round_trip_for_every_variant() {
    let all = [
        (KillReason::UserClose, "user-close"),
        (KillReason::Mcp, "mcp"),
        (KillReason::OrphanReclaim, "orphan-reclaim"),
        (KillReason::DaemonReaper, "daemon-reaper"),
        (KillReason::LaunchTimeout, "launch-timeout"),
        (KillReason::Relaunch, "relaunch"),
        (KillReason::Unknown, "unknown"),
    ];

    for (reason, text) in all {
        assert_eq!(reason.as_str(), text, "{reason:?} 的 as_str 不匹配");
        // Unknown 的 as_str 是 "unknown"，但它不是可解析的输入词——
        // 它就是兜底本身，parse 回来仍是 Unknown，往返闭合。
        assert_eq!(
            KillReason::parse(Some(text)),
            reason,
            "{reason:?} 的 parse↔as_str 往返断裂：新变体八成漏加 parse 分支"
        );
        // serde 侧同款往返（kebab-case 与 as_str 必须一致，跨进程靠它）
        assert_eq!(
            serde_json::to_string(&reason).unwrap(),
            format!("\"{text}\""),
            "{reason:?} 的 serde 表示与 as_str 不一致"
        );
        assert_eq!(
            serde_json::from_str::<KillReason>(&format!("\"{text}\"")).unwrap(),
            reason
        );
    }

    // 穷举性检查：`match` 覆盖全部变体，新增变体不更新上表就编译不过。
    fn assert_exhaustive(reason: KillReason) -> &'static str {
        match reason {
            KillReason::UserClose => "user-close",
            KillReason::Mcp => "mcp",
            KillReason::OrphanReclaim => "orphan-reclaim",
            KillReason::DaemonReaper => "daemon-reaper",
            KillReason::LaunchTimeout => "launch-timeout",
            KillReason::Relaunch => "relaunch",
            KillReason::Unknown => "unknown",
        }
    }
    for (reason, text) in all {
        assert_eq!(assert_exhaustive(reason), text);
    }
    assert_eq!(
        all.len(),
        7,
        "新增了 KillReason 变体：请同步补进本表与 parse/as_str 两侧"
    );
}

#[test]
fn kill_with_reason_keeps_not_found_semantics_for_missing_session() {
    let (service, _temp_dir) = terminal_service_for_test();

    let error = service
        .kill_with_reason("missing-session", KillReason::OrphanReclaim)
        .expect_err("missing session must error");

    assert!(matches!(error, AppError::NotFound(_)));
}

/// docs/123 S4 review MUST-FIX 2: `kill_and_confirm` reports the real kill
/// result and only calls a kill confirmed once the exit code is recorded.
#[test]
fn kill_and_confirm_needs_a_successful_kill_and_an_observed_exit() {
    use crate::services::KillConfirmation;
    let within = Duration::from_millis(30);
    let (service, _temp_dir) = terminal_service_for_test();

    install_recording_session(&service, "no-exit", Arc::new(Mutex::new(Vec::new())));
    assert!(matches!(
        service.kill_and_confirm("no-exit", KillReason::LaunchTimeout, within),
        Ok(KillConfirmation::Unconfirmed(_))
    ));

    install_recording_session(&service, "exited", Arc::new(Mutex::new(Vec::new())));
    *service.sessions.lock().unwrap()["exited"]
        .exit_code
        .lock()
        .unwrap() = Some(137);
    assert_eq!(
        service
            .kill_and_confirm("exited", KillReason::LaunchTimeout, within)
            .unwrap(),
        KillConfirmation::Exited(137)
    );

    install_recording_session(&service, "refused", Arc::new(Mutex::new(Vec::new())));
    {
        let mut sessions = service.sessions.lock().unwrap();
        let session = sessions.get_mut("refused").unwrap();
        session.process = Arc::new(FakePtyProcess {
            kill_fails: true,
            ..Default::default()
        });
        *session.exit_code.lock().unwrap() = Some(0);
    }
    let refused = service
        .kill_and_confirm("refused", KillReason::LaunchTimeout, within)
        .unwrap();
    assert!(
        matches!(&refused, KillConfirmation::Unconfirmed(why) if why.contains("kill refused")),
        "{refused:?}"
    );
    assert!(matches!(
        service.kill_and_confirm("missing", KillReason::LaunchTimeout, within),
        Err(AppError::NotFound(_))
    ));
}

#[test]
fn kill_with_reason_forces_state_machine_to_exited() {
    let (service, _temp_dir) = terminal_service_for_test();
    let state_machine = Arc::new(crate::services::SessionStateMachine::new());
    service.set_state_machine(state_machine.clone());
    install_recording_session(&service, "session-kill", Arc::new(Mutex::new(Vec::new())));
    state_machine.on_event(
        "session-kill",
        &cc_cli_adapters::CcPaneEvent::PromptBefore,
        None,
        &serde_json::json!({}),
    );

    service
        .kill_with_reason("session-kill", KillReason::Mcp)
        .expect("kill session");

    assert_eq!(
        state_machine
            .snapshot("session-kill")
            .expect("state entry")
            .status,
        SessionStatus::Exited
    );
}

fn managed_pi_state_cleanup_for_test(
    data_dir: &std::path::Path,
    session_id: &str,
) -> (PiManagedStateCleanup, PathBuf) {
    let state_dir = cc_cli_adapters::pi_managed_state_dir(data_dir, session_id);
    std::fs::create_dir_all(&state_dir).expect("create managed Pi state directory");
    std::fs::write(state_dir.join("state.json"), "test").expect("write managed Pi state");
    (
        PiManagedStateCleanup::new(data_dir.to_path_buf(), session_id),
        state_dir,
    )
}

#[test]
fn pending_pi_managed_state_cleanup_removes_pre_registration_state() {
    let (_service, temp_dir) = terminal_service_for_test();
    let (cleanup, state_dir) =
        managed_pi_state_cleanup_for_test(temp_dir.path(), "pending-pi-state");

    {
        let _pending = PendingPiManagedStateCleanup::new(Some(cleanup));
        assert!(state_dir.is_dir());
    }

    assert!(!state_dir.exists());
}

#[test]
fn kill_with_reason_cleans_managed_pi_state() {
    let (service, temp_dir) = terminal_service_for_test();
    let (cleanup, state_dir) = managed_pi_state_cleanup_for_test(temp_dir.path(), "pi-kill");
    install_recording_session_with_launch_id_and_cleanup(
        &service,
        "pi-kill",
        Arc::new(Mutex::new(Vec::new())),
        None,
        Some(cleanup),
    );

    service
        .kill_with_reason("pi-kill", KillReason::UserClose)
        .expect("kill managed Pi session");

    assert!(!state_dir.exists());
}

#[test]
fn cleanup_all_cleans_managed_pi_state() {
    let (service, temp_dir) = terminal_service_for_test();
    let (cleanup, state_dir) = managed_pi_state_cleanup_for_test(temp_dir.path(), "pi-cleanup-all");
    install_recording_session_with_launch_id_and_cleanup(
        &service,
        "pi-cleanup-all",
        Arc::new(Mutex::new(Vec::new())),
        None,
        Some(cleanup),
    );

    service.cleanup_all();

    assert!(!state_dir.exists());
}

fn write_orchestrator_manifest(data_dir: &std::path::Path, port: u16, token: &str) {
    std::fs::write(
        data_dir.join(ORCHESTRATOR_MANIFEST_FILE),
        format!(
            r#"{{"mcpServers":{{"ccpanes":{{"type":"http","url":"http://127.0.0.1:{port}/mcp?token={token}","headers":{{"Authorization":"Bearer {token}"}}}}}}}}"#
        ),
    )
    .expect("write orchestrator manifest");
}

#[test]
fn healthy_orchestrator_info_drops_an_endpoint_without_a_health_responder() {
    let (service, _temp_dir) = terminal_service_for_test();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind test port");
    let port = listener.local_addr().expect("listener addr").port();
    // Keep ownership until the probe finishes. Closing an ephemeral port lets
    // a parallel test immediately bind a healthy responder to the same port.

    service.set_orchestrator_info(port, "token".to_string());

    assert!(service.healthy_orchestrator_info().is_none());
    assert!(service
        .orchestrator_info
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .is_none());
    drop(listener);
}

/// 起一个只回 `/api/health` → `{"status":"ok"}` 的极简 HTTP 监听器，
/// 供 reachability 探针把它识别为「我们自己的 orchestrator」。线程随进程存活。
fn spawn_health_listener() -> u16 {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind health port");
    let port = listener.local_addr().expect("listener addr").port();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut buf = [0_u8; 512];
            let _ = stream.read(&mut buf);
            let body = "{\"status\":\"ok\"}";
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(resp.as_bytes());
        }
    });
    port
}

#[test]
fn healthy_orchestrator_info_keeps_reachable_port() {
    let (service, _temp_dir) = terminal_service_for_test();
    let port = spawn_health_listener();

    service.set_orchestrator_info(port, "token".to_string());

    let info = service
        .healthy_orchestrator_info()
        .expect("reachable orchestrator info");
    assert_eq!(info.port, port);
    assert_eq!(info.token, "token");
}

#[test]
fn healthy_orchestrator_info_falls_back_to_manifest() {
    let (service, temp_dir) = terminal_service_for_test();
    let port = spawn_health_listener();
    write_orchestrator_manifest(temp_dir.path(), port, "manifest-token");

    let info = service
        .healthy_orchestrator_info()
        .expect("manifest orchestrator info");
    assert_eq!(info.port, port);
    assert_eq!(info.token, "manifest-token");
    assert_eq!(
        service
            .orchestrator_info
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .as_ref()
            .map(|info| info.token.as_str()),
        Some("manifest-token")
    );
}

#[test]
fn healthy_orchestrator_info_prefers_fresh_manifest_over_stale_cache() {
    let (service, temp_dir) = terminal_service_for_test();
    let stale_listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind stale port");
    let stale_port = stale_listener.local_addr().expect("listener addr").port();
    drop(stale_listener);
    service.set_orchestrator_info(stale_port, "stale-token".to_string());

    let port = spawn_health_listener();
    write_orchestrator_manifest(temp_dir.path(), port, "manifest-token");

    let info = service
        .healthy_orchestrator_info()
        .expect("manifest orchestrator info");
    assert_eq!(info.port, port);
    assert_eq!(info.token, "manifest-token");
}

#[test]
fn healthy_orchestrator_info_manifest_wins_same_port_token_rotation() {
    let (service, temp_dir) = terminal_service_for_test();
    let port = spawn_health_listener();
    service.set_orchestrator_info(port, "old-token".to_string());
    write_orchestrator_manifest(temp_dir.path(), port, "new-token");

    let info = service
        .healthy_orchestrator_info()
        .expect("manifest orchestrator info");
    assert_eq!(info.port, port);
    assert_eq!(info.token, "new-token");
}

pub(super) fn install_recording_session(
    service: &TerminalService,
    session_id: &str,
    writes: Arc<Mutex<Vec<String>>>,
) {
    install_recording_session_with_launch_id(service, session_id, writes, None);
}

fn set_recording_session_paste_ready(service: &TerminalService, session_id: &str) {
    let sessions = service
        .sessions
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    sessions
        .get(session_id)
        .expect("recording session")
        .paste_ready
        .store(true, Ordering::Release);
}

fn install_recording_session_with_launch_id(
    service: &TerminalService,
    session_id: &str,
    writes: Arc<Mutex<Vec<String>>>,
    launch_id: Option<&str>,
) {
    install_recording_session_with_launch_id_and_cleanup(
        service, session_id, writes, launch_id, None,
    );
}

fn install_recording_session_with_launch_id_and_cleanup(
    service: &TerminalService,
    session_id: &str,
    writes: Arc<Mutex<Vec<String>>>,
    launch_id: Option<&str>,
    managed_pi_state_cleanup: Option<PiManagedStateCleanup>,
) {
    install_recording_session_with_echo(
        service,
        session_id,
        writes,
        launch_id,
        managed_pi_state_cleanup,
        None,
    );
}

fn install_recording_session_with_echo(
    service: &TerminalService,
    session_id: &str,
    writes: Arc<Mutex<Vec<String>>>,
    launch_id: Option<&str>,
    managed_pi_state_cleanup: Option<PiManagedStateCleanup>,
    pty_echo: Option<bool>,
) {
    install_recording_session_full(
        service,
        session_id,
        writes,
        launch_id,
        managed_pi_state_cleanup,
        pty_echo,
        CliTool::None,
    );
}

/// `session_cli_tool` 决定 submit 时是否把目标当作带 composer 的 TUI。
fn install_recording_session_full(
    service: &TerminalService,
    session_id: &str,
    writes: Arc<Mutex<Vec<String>>>,
    launch_id: Option<&str>,
    managed_pi_state_cleanup: Option<PiManagedStateCleanup>,
    pty_echo: Option<bool>,
    session_cli_tool: CliTool,
) {
    let writer_tx =
        spawn_terminal_writer(session_id.to_string(), Box::new(RecordingWriter { writes }))
            .unwrap();
    service
        .sessions
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .insert(
            session_id.to_string(),
            TerminalSession {
                launch_id: launch_id.map(str::to_string),
                project_path: "/repo".to_string(),
                runtime_kind: "local".to_string(),
                wsl_distro: None,
                cli_tool: session_cli_tool,
                process: Arc::new(FakePtyProcess {
                    echo: pty_echo,
                    ..Default::default()
                }),
                writer_tx,
                status: Arc::new(Mutex::new(SessionStatus::Idle)),
                hook_updated_at: Arc::new(Mutex::new(None)),
                exit_code: Arc::new(Mutex::new(None)),
                last_output_at: Arc::new(Mutex::new(Instant::now())),
                cancelled: Arc::new(AtomicBool::new(false)),
                output_buffer: Arc::new(Mutex::new(OutputBuffer::new(10, 1024))),
                replay_buffer: Arc::new(Mutex::new(ReplayBuffer::new(1024))),
                paste_ready: Arc::new(AtomicBool::new(false)),
                output_flow: Arc::new(OutputFlowGate::new()),
                reader_watch: Arc::new(ReaderIoWatch::new()),
                managed_pi_state_cleanup,
                managed_wsl_pi_state_cleanup: None,
            },
        );
}

#[test]
fn terminal_link_context_only_uses_live_session_metadata() {
    let (service, _temp_dir) = terminal_service_for_test();
    install_recording_session(
        &service,
        "session-context",
        Arc::new(Mutex::new(Vec::new())),
    );

    let context = service
        .terminal_link_context("session-context")
        .expect("context query")
        .expect("live context");
    assert_eq!(context.project_path, "/repo");
    assert_eq!(context.runtime_kind, "local");
    assert!(service
        .terminal_link_context("missing")
        .expect("missing query")
        .is_none());

    {
        let sessions = service.sessions.lock().expect("sessions lock");
        let session = sessions.get("session-context").expect("installed session");
        *session.status.lock().expect("status lock") = SessionStatus::Exited;
    }
    assert!(service
        .terminal_link_context("session-context")
        .expect("exited query")
        .is_none());
}

#[test]
fn cancel_launch_before_session_registration_is_consumed_at_next_phase() {
    let (service, _temp_dir) = terminal_service_for_test();
    service
        .cancel_launch("launch-before-session")
        .expect("cancel launch");

    let error = service
        .ensure_launch_active(Some("launch-before-session"), "launch.pty.begin")
        .expect_err("cancel marker must stop the launch");
    let app_error = error
        .downcast_ref::<AppError>()
        .expect("structured launch cancellation");
    assert_eq!(app_error.code(), Some("LAUNCH_CANCELLED"));
    assert!(service
        .ensure_launch_active(Some("launch-before-session"), "launch.pty.begin")
        .is_ok());
}

#[test]
fn cancel_launch_kills_registered_session_once() {
    let (service, _temp_dir) = terminal_service_for_test();
    install_recording_session_with_launch_id(
        &service,
        "session-cancel",
        Arc::new(Mutex::new(Vec::new())),
        Some("launch-cancel"),
    );

    service
        .cancel_launch("launch-cancel")
        .expect("cancel launch");
    assert!(service
        .find_session_id_by_launch_id("launch-cancel")
        .is_none());
    assert!(service.cancel_launch("launch-cancel").is_ok());
}

#[test]
fn duplicate_launch_id_is_rejected_before_second_pty() {
    let (service, _temp_dir) = terminal_service_for_test();
    let first = service
        .reserve_launch(Some("launch-duplicate"))
        .expect("reserve first launch")
        .expect("reservation");
    let error = match service.reserve_launch(Some("launch-duplicate")) {
        Ok(_) => panic!("duplicate launch must be rejected"),
        Err(error) => error,
    };
    let app_error = error
        .downcast_ref::<AppError>()
        .expect("structured duplicate error");
    assert_eq!(app_error.code(), Some("LAUNCH_DUPLICATE"));
    drop(first);
    assert!(service.reserve_launch(Some("launch-duplicate")).is_ok());
}

#[test]
fn pty_fallback_recovers_stale_non_terminal_status_when_hooks_are_silent() {
    assert!(should_apply_pty_status_fallback(
        false,
        SessionStatus::WaitingInput
    ));
    assert!(should_apply_pty_status_fallback(
        false,
        SessionStatus::ToolRunning
    ));
    assert!(!should_apply_pty_status_fallback(
        true,
        SessionStatus::WaitingInput
    ));
    assert!(!should_apply_pty_status_fallback(
        false,
        SessionStatus::Exited
    ));
    assert!(!should_apply_pty_status_fallback(
        false,
        SessionStatus::Error
    ));
}

/// Claude 空闲画面被 resize / 焦点上报 / 布局切换重绘出的一帧（最后一行是底栏）。
const CLAUDE_IDLE_REDRAW_FRAME: &str = "\x1b[2J\x1b[H\u{273b} Saut\u{e9}ed for 52s\r\n\
        \u{2500}\u{2500}\u{2500}\u{2500}\r\n\u{276f} \r\n\u{2500}\u{2500}\u{2500}\u{2500}\r\n  \
        \u{23f5}\u{23f5} bypass permissions on (shift+tab to cycle) \u{b7} \u{2190} 2 agents";

/// 按读线程的顺序跑一个输出 chunk：推断 → 无人触发判定 → hook 保护 / 写回。
fn feed_pty_chunk(
    status: &Mutex<SessionStatus>,
    hook_updated_at: &Mutex<Option<Instant>>,
    streak: &mut IdleOutputStreak,
    chunk: &str,
    since_prev_output: Duration,
    input_recent: bool,
    now: Instant,
) -> SessionStatus {
    let current = *status.lock().unwrap();
    let inferred = gate_unsolicited_busy(
        current,
        infer_status(chunk),
        since_prev_output,
        input_recent,
        streak,
        now,
    );
    update_pty_status(status, hook_updated_at, false, inferred, now).0
}

#[test]
fn idle_redraw_frame_is_inferred_busy_without_the_gate() {
    // 证据：这一帧单看文本就是 Active——修复前每次重绘都把空闲会话推成「运行中」。
    assert_eq!(
        infer_status(CLAUDE_IDLE_REDRAW_FRAME),
        SessionStatus::Active
    );
}

#[test]
fn idle_session_without_hook_stays_idle_on_redraw() {
    // 刚恢复、还没跑过一轮的 Claude：daemon 里是 legacy Active（查询已降级为 Idle），
    // hook_updated_at 为 None。
    let status = Mutex::new(SessionStatus::Active);
    let hook = Mutex::new(None);
    let mut streak = IdleOutputStreak::default();
    let t0 = Instant::now();
    let actual = feed_pty_chunk(
        &status,
        &hook,
        &mut streak,
        CLAUDE_IDLE_REDRAW_FRAME,
        Duration::from_secs(600),
        false,
        t0,
    );
    assert_eq!(actual, SessionStatus::Idle);
    // 同一突发的后续 chunk（间隔很短）仍不算忙碌。
    let actual = feed_pty_chunk(
        &status,
        &hook,
        &mut streak,
        CLAUDE_IDLE_REDRAW_FRAME,
        Duration::from_millis(40),
        false,
        t0 + Duration::from_millis(40),
    );
    assert_eq!(actual, SessionStatus::Idle);
    assert!(!actual.is_busy());
}

#[test]
fn idle_session_with_hook_stays_idle_on_redraw() {
    // 跑完过一轮：Stop hook 落 Idle 并写了时间戳（早已超过 30s 新鲜窗口）。
    let status = Mutex::new(SessionStatus::Idle);
    let t0 = Instant::now();
    let hook = Mutex::new(Some(t0));
    let mut streak = IdleOutputStreak::default();
    let now = t0 + Duration::from_secs(3600);
    let actual = feed_pty_chunk(
        &status,
        &hook,
        &mut streak,
        CLAUDE_IDLE_REDRAW_FRAME,
        Duration::from_secs(3600),
        false,
        now,
    );
    assert_eq!(actual, SessionStatus::Idle);
}

#[test]
fn many_short_redraw_bursts_never_accumulate_into_busy() {
    // 多个面板轮流重绘：每段突发都很短，段间隔超过连续输出间隙，不能累计成「持续输出」。
    let status = Mutex::new(SessionStatus::Idle);
    let hook = Mutex::new(None);
    let mut streak = IdleOutputStreak::default();
    let t0 = Instant::now();
    for burst in 0..10u64 {
        let start = t0 + Duration::from_secs(burst * 2);
        for step in 0..5u64 {
            let actual = feed_pty_chunk(
                &status,
                &hook,
                &mut streak,
                CLAUDE_IDLE_REDRAW_FRAME,
                Duration::from_millis(if step == 0 { 1800 } else { 50 }),
                false,
                start + Duration::from_millis(step * 50),
            );
            assert_eq!(actual, SessionStatus::Idle, "burst {burst} step {step}");
        }
    }
}

#[test]
fn sustained_unsolicited_output_is_still_detected_as_busy() {
    // 无 hook、无输入，但连续输出超过释放阈值（shell 里跑起的 build）：照常识别为忙碌。
    let status = Mutex::new(SessionStatus::Idle);
    let hook = Mutex::new(None);
    let mut streak = IdleOutputStreak::default();
    let t0 = Instant::now();
    let mut last = SessionStatus::Idle;
    for step in 0..=50u64 {
        last = feed_pty_chunk(
            &status,
            &hook,
            &mut streak,
            "Compiling crate-x v0.1.0",
            Duration::from_millis(100),
            false,
            t0 + Duration::from_millis(step * 100),
        );
        if step < 40 {
            assert_eq!(last, SessionStatus::Idle, "step {step}");
        }
    }
    assert_eq!(last, SessionStatus::Active);
}

#[test]
fn output_after_user_input_turns_busy_immediately() {
    // 无 hook 的 CLI：用户提交输入后的输出照旧立即推断为忙碌。
    let status = Mutex::new(SessionStatus::Active);
    let hook = Mutex::new(None);
    let mut streak = IdleOutputStreak::default();
    let actual = feed_pty_chunk(
        &status,
        &hook,
        &mut streak,
        "Working on it",
        Duration::from_secs(600),
        true,
        Instant::now(),
    );
    assert_eq!(actual, SessionStatus::Active);
}

#[test]
fn unsolicited_gate_leaves_running_and_waiting_sessions_alone() {
    let mut streak = IdleOutputStreak::default();
    let now = Instant::now();
    // 正在输出的 legacy Active：继续输出保持忙碌。
    assert_eq!(
        gate_unsolicited_busy(
            SessionStatus::Active,
            SessionStatus::Active,
            Duration::from_millis(500),
            false,
            &mut streak,
            now,
        ),
        SessionStatus::Active
    );
    // 弱等待画面被重绘：保持等待，不被拉成 Idle 也不变忙碌。
    assert_eq!(
        gate_unsolicited_busy(
            SessionStatus::WaitingInput,
            SessionStatus::Active,
            Duration::from_secs(60),
            false,
            &mut streak,
            now,
        ),
        SessionStatus::WaitingInput
    );
    // 推断本身不是忙碌（提示符 / 审批）：原样放行。
    assert_eq!(
        gate_unsolicited_busy(
            SessionStatus::Idle,
            SessionStatus::WaitingInput,
            Duration::from_secs(60),
            false,
            &mut streak,
            now,
        ),
        SessionStatus::WaitingInput
    );
}

#[test]
fn daemon_hook_status_survives_output_until_the_authority_window_expires() {
    let (service, _temp_dir) = terminal_service_for_test();
    install_recording_session(&service, "remote-hook", Arc::new(Mutex::new(Vec::new())));
    assert!(service.state_machine.lock().unwrap().is_none());
    service.apply_hook_status("remote-hook", SessionStatus::Thinking);
    let sessions = service.sessions.lock().unwrap();
    let session = sessions.get("remote-hook").unwrap();
    let received_at = session.hook_updated_at.lock().unwrap().unwrap();
    assert_eq!(
        update_pty_status(
            &session.status,
            &session.hook_updated_at,
            false,
            SessionStatus::Active,
            received_at + Duration::from_secs(29)
        ),
        (SessionStatus::Thinking, true),
    );
    // A missing follow-up hook must still permit the existing stale fallback.
    assert_eq!(
        update_pty_status(
            &session.status,
            &session.hook_updated_at,
            false,
            SessionStatus::Active,
            received_at + Duration::from_secs(31)
        ),
        (SessionStatus::Active, false),
    );
}

#[test]
fn write_passes_control_bytes_through_unmodified() {
    // 回归：写入链路必须字节透明，Esc / Shift+Tab 不能被转义或规范化。
    // （容错 unescape 只在 MCP 边界做，见 orchestrator_service::decode_terminal_escapes）
    let (service, _temp_dir) = terminal_service_for_test();
    let writes = Arc::new(Mutex::new(Vec::new()));
    install_recording_session(&service, "session-1", writes.clone());

    for payload in ["\u{1b}", "\u{1b}[Z", "\u{3}", "\\x03"] {
        service.write("session-1", payload).expect("write");
    }

    let start = Instant::now();
    loop {
        let len = writes
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .len();
        if len == 4 {
            break;
        }
        assert!(
            start.elapsed() < Duration::from_secs(2),
            "writer thread did not flush control bytes"
        );
        thread::sleep(Duration::from_millis(10));
    }

    let writes = writes
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .clone();
    assert_eq!(writes, vec!["\u{1b}", "\u{1b}[Z", "\u{3}", "\\x03"]);
}

#[test]
fn submit_to_session_serializes_text_and_enter_per_session() {
    let (service, _temp_dir) = terminal_service_for_test();
    let writes = Arc::new(Mutex::new(Vec::new()));
    install_recording_session(&service, "session-1", writes.clone());

    let first = {
        let service = service.clone();
        thread::spawn(move || service.submit_text_to_session("session-1", "alpha"))
    };
    let second = {
        let service = service.clone();
        thread::spawn(move || service.submit_text_to_session("session-1", "beta"))
    };

    first
        .join()
        .expect("first submit thread")
        .expect("first submit");
    second
        .join()
        .expect("second submit thread")
        .expect("second submit");

    let writes = writes
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .clone();
    // fix(C2) review: 并发 submit 不能交错成 text/text/Enter/Enter。
    assert!(
        writes == vec!["alpha", "\r", "beta", "\r"] || writes == vec!["beta", "\r", "alpha", "\r"],
        "unexpected submit write order: {writes:?}"
    );
}

#[test]
fn wrap_bracketed_paste_preserves_multiline_and_removes_embedded_end_markers() {
    assert_eq!(
        wrap_bracketed_paste("line 1\nline 2"),
        "\x1b[200~line 1\nline 2\x1b[201~"
    );
    assert_eq!(
        wrap_bracketed_paste("before\x1b[201~middle\x1b[201~after"),
        "\x1b[200~beforemiddleafter\x1b[201~"
    );
    let assembled_from_fragments = ["before", "\x1b[20", "1~after"].concat();
    assert_eq!(
        wrap_bracketed_paste(&assembled_from_fragments),
        "\x1b[200~beforeafter\x1b[201~"
    );
    assert_eq!(wrap_bracketed_paste(""), "\x1b[200~\x1b[201~");
    assert_eq!(wrap_bracketed_paste("\n"), "\x1b[200~\n\x1b[201~");
}

#[test]
fn submit_delay_uses_ready_and_length_tiers() {
    assert_eq!(submit_delay_ms(64 * 1024, true), 200);
    assert_eq!(submit_delay_ms(64 * 1024, false), 4040);
    assert_eq!(submit_delay_ms(1024 * 1024, false), 5000);
}

#[test]
fn submit_to_session_writes_multiline_paste_then_cr() {
    let (service, _temp_dir) = terminal_service_for_test();
    let writes = Arc::new(Mutex::new(Vec::new()));
    install_recording_session(&service, "session-multiline", writes.clone());
    set_recording_session_paste_ready(&service, "session-multiline");

    service
        .submit_text_to_session("session-multiline", "first\nsecond\nthird")
        .expect("submit multiline text");

    assert_eq!(
        writes
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .as_slice(),
        ["\x1b[200~first\nsecond\nthird\x1b[201~", "\r"]
    );
}

#[test]
fn submit_to_session_writes_slash_command_then_cr() {
    let (service, _temp_dir) = terminal_service_for_test();
    let writes = Arc::new(Mutex::new(Vec::new()));
    install_recording_session(&service, "session-slash", writes.clone());
    set_recording_session_paste_ready(&service, "session-slash");

    service
        .submit_text_to_session("session-slash", "/clear")
        .expect("submit slash command");

    assert_eq!(
        writes
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .as_slice(),
        ["/clear", "\r"]
    );
}

#[test]
fn write_waits_for_in_flight_submit_enter() {
    let (service, _temp_dir) = terminal_service_for_test();
    let writes = Arc::new(Mutex::new(Vec::new()));
    install_recording_session(&service, "session-1", writes.clone());
    set_recording_session_paste_ready(&service, "session-1");

    let submit = {
        let service = service.clone();
        thread::spawn(move || service.submit_text_to_session("session-1", "alpha"))
    };

    let start = Instant::now();
    loop {
        let has_text = writes
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .as_slice()
            == ["\x1b[200~alpha\x1b[201~"];
        if has_text {
            break;
        }
        assert!(
            start.elapsed() < Duration::from_secs(2),
            "submit did not write initial text"
        );
        thread::sleep(Duration::from_millis(5));
    }

    service.write("session-1", "z").expect("keyboard write");
    submit
        .join()
        .expect("submit thread")
        .expect("submit should finish");

    let writes = writes
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .clone();
    assert_eq!(writes, vec!["\x1b[200~alpha\x1b[201~", "\r", "z"]);
}

#[test]
fn selected_shared_mcp_config_toml_for_codex_only_includes_allowed_servers() {
    let mut shared_mcp = SharedMcpConfig::default();
    shared_mcp.servers.insert(
        "fetch".to_string(),
        SharedMcpServerConfig {
            command: "uvx".to_string(),
            args: vec!["mcp-server-fetch".to_string()],
            env: HashMap::new(),
            shared: true,
            port: 3104,
            bridge_mode: BridgeMode::McpProxy,
            remote: None,
        },
    );
    shared_mcp.servers.insert(
        "Playwright".to_string(),
        SharedMcpServerConfig {
            command: "npx".to_string(),
            args: vec!["-y".to_string(), "@playwright/mcp@latest".to_string()],
            env: HashMap::new(),
            shared: true,
            port: 3101,
            bridge_mode: BridgeMode::McpProxy,
            remote: None,
        },
    );

    let config_toml =
        selected_shared_mcp_config_toml_for_codex(&["fetch".to_string()], &shared_mcp);
    let parsed = config_toml.parse::<toml::Value>().unwrap();
    let servers = parsed
        .get("mcp_servers")
        .and_then(toml::Value::as_table)
        .unwrap();

    assert_eq!(servers.len(), 1);
    assert_eq!(
        servers
            .get("fetch")
            .and_then(|server| server.get("command"))
            .and_then(toml::Value::as_str),
        Some("uvx")
    );
    assert!(!servers.contains_key("Playwright"));
}

// 强/弱分级：只有强判据（显式等待文案 / Y/n 确认）才弹通知；
// `?` 结尾、裸 `>`、shell 提示符是弱判据——grok TUI 底栏常驻 `>`，
// 每帧重绘翻边沿，弱判据弹通知就是通知洪水（2026-08 实测）。
#[test]
fn inferred_waiting_strength_strong_signals_notify() {
    assert!(inferred_waiting_is_strong("Continue? [Y/n]"));
    assert!(inferred_waiting_is_strong("Overwrite file? [y/N]"));
    assert!(inferred_waiting_is_strong("Waiting for input..."));
    assert!(inferred_waiting_is_strong(
        "This command needs your approval"
    ));
    // Codex approval overlays (issue #64-#4).
    assert!(inferred_waiting_is_strong(
        "Allow the ccpanes MCP server to run tool \"update_task_binding\"?\n› 1. Yes"
    ));
    assert!(inferred_waiting_is_strong(
        "Would you like to run the following command?\n$ rm -rf build"
    ));
}

#[test]
fn inferred_waiting_strength_weak_signals_stay_silent() {
    // 这些仍会把状态徽章翻成 WaitingInput（infer_status 不变），但不打扰。
    assert!(!inferred_waiting_is_strong("需要补扫码吗?"));
    assert!(!inferred_waiting_is_strong(">"));
    assert!(!inferred_waiting_is_strong("PS>"));
    assert!(!inferred_waiting_is_strong("user@host $ "));
}

#[test]
fn codex_waiting_status_ignores_weak_and_transient_strong_chunks() {
    let mut streak = 0;

    assert_eq!(
        stabilize_codex_waiting_status(
            CliTool::Codex,
            infer_status("Reviewing approval request?"),
            inferred_waiting_is_strong("Reviewing approval request?"),
            &mut streak,
        ),
        SessionStatus::Active
    );
    assert_eq!(streak, 0);

    assert_eq!(
        stabilize_codex_waiting_status(
            CliTool::Codex,
            infer_status("This command needs your approval"),
            inferred_waiting_is_strong("This command needs your approval"),
            &mut streak,
        ),
        SessionStatus::Active
    );
    assert_eq!(streak, 1);

    assert_eq!(
        stabilize_codex_waiting_status(CliTool::Codex, SessionStatus::Active, false, &mut streak,),
        SessionStatus::Active
    );
    assert_eq!(streak, 0);
}

#[test]
fn codex_waiting_status_requires_two_consecutive_strong_chunks() {
    let mut streak = 0;
    let prompt = "This command needs your approval";

    assert_eq!(
        stabilize_codex_waiting_status(
            CliTool::Codex,
            infer_status(prompt),
            inferred_waiting_is_strong(prompt),
            &mut streak,
        ),
        SessionStatus::Active
    );
    assert_eq!(
        stabilize_codex_waiting_status(
            CliTool::Codex,
            infer_status(prompt),
            inferred_waiting_is_strong(prompt),
            &mut streak,
        ),
        SessionStatus::WaitingInput
    );
}

#[test]
fn non_codex_waiting_status_keeps_existing_single_chunk_behavior() {
    let mut streak = 0;
    assert_eq!(
        stabilize_codex_waiting_status(
            CliTool::Claude,
            SessionStatus::WaitingInput,
            true,
            &mut streak,
        ),
        SessionStatus::WaitingInput
    );
}

#[test]
fn test_replay_buffer_tracks_alternate_screen_mode() {
    let mut replay = ReplayBuffer::new(1024);

    replay.push("hello");
    assert_eq!(replay.snapshot().buffer_mode, TerminalBufferMode::Normal);

    replay.push("\x1b[?1049h");
    assert_eq!(replay.snapshot().buffer_mode, TerminalBufferMode::Alternate);

    replay.push("\x1b[?1049l");
    assert_eq!(replay.snapshot().buffer_mode, TerminalBufferMode::Normal);
}

#[test]
fn test_replay_buffer_trims_oldest_chunks_by_size() {
    let mut replay = ReplayBuffer::new(8);

    replay.push("1234");
    replay.push("5678");
    replay.push("90");

    let snapshot = replay.snapshot();
    assert_eq!(snapshot.data, "567890");
    assert_eq!(snapshot.buffer_mode, TerminalBufferMode::Normal);
}

// --- M3b-1: checkpoint 存储与 seq 记账 ---

fn test_checkpoint(replay: &ReplayBuffer, anchor_seq: u64) -> TerminalCheckpoint {
    TerminalCheckpoint {
        checkpoint_epoch: replay.epoch,
        anchor_seq,
        snapshot_ansi: "PHOTO".to_string(),
        buffer_mode: TerminalBufferMode::Normal,
        cols: 80,
        rows: 24,
        checkpointed_at_ms: 0,
    }
}

#[test]
fn checkpoint_store_accepts_valid_anchor() {
    let mut replay = ReplayBuffer::new(1024);
    replay.push("hello");
    replay.push("world");

    let outcome = replay.store_checkpoint(test_checkpoint(&replay, 5));
    assert_eq!(outcome, StoreCheckpointOutcome::Accepted { anchor_seq: 5 });

    let recovery = replay.recovery_snapshot();
    let cp = recovery.checkpoint.expect("stored checkpoint");
    assert_eq!(cp.anchor_seq, 5);
    assert_eq!(cp.snapshot_ansi, "PHOTO");
    assert_eq!(recovery.delta, "world");
    assert_eq!(recovery.end_seq, 10);
    assert_eq!(recovery.checkpoint_epoch, replay.epoch);
}

#[test]
fn anchoring_trims_chunks_before_anchor_and_memory_shrinks() {
    // M3b-4：photo 接受后 anchor 之前的整段 chunk 被裁掉，内存不再随
    // 历史线性涨；照片经裁剪永不失效，恢复语义不变。
    let mut replay = ReplayBuffer::new(1024);
    replay.push("hello");
    replay.push("world");
    assert_eq!(replay.total_bytes, 10);

    let outcome = replay.store_checkpoint(test_checkpoint(&replay, 5));
    assert_eq!(outcome, StoreCheckpointOutcome::Accepted { anchor_seq: 5 });
    // "hello"（整段位于 anchor 之前）被裁；"world" 保留
    assert_eq!(replay.total_bytes, 5);
    assert_eq!(replay.window_start_seq, 5);

    let recovery = replay.recovery_snapshot();
    assert!(recovery.checkpoint.is_some());
    assert_eq!(recovery.delta, "world");
    // 旧端点：photo + 保留字节拼接串，画面完整
    assert_eq!(replay.snapshot().data, "PHOTOworld");
}

// --- B-4：查询序列在丢弃后能否经 desync 重放自愈（docs/71 §9.2）---

#[test]
fn recovery_delta_retains_query_sequences_the_emitter_dropped() {
    // 为什么这条能自愈：reader 线程先 replay.push()（terminal_service.rs:3588）
    // 再 batch_tx.send()（:3600），ReplayBuffer 完全不经过 emitter。所以 WS 有界
    // 队列整段跳过 / 前端 pendingBuffers 溢出丢掉的字节，**仍然在 ReplayBuffer
    // 里**——desync 后的 recovery delta 会把它们原样重放，前端 xterm 的
    // registerCsiHandler({final:"n"})（TerminalView.tsx:1110）随即补发 CPR，
    // 阻塞在 read 上的子进程得以解除。Orca 必须逐条丢弃路径打捞，是因为它的
    // keep-tail 丢弃层背后没有等价的 ReplayBuffer。
    let mut replay = ReplayBuffer::new(1024);
    replay.push("before");
    // 这一段假设已被 emitter 整段跳过（desync），前端从未见过
    replay.push("\x1b[6n");
    replay.push("after");

    let recovery = replay.recovery_snapshot();
    assert!(
        recovery.delta.contains("\x1b[6n"),
        "被丢弃的 CPR 查询必须留在 recovery delta 里，否则子进程永久阻塞"
    );
}

#[test]
fn checkpoint_anchoring_never_trims_an_unanswered_query() {
    // 锚定裁剪（M3b-4）会丢掉 anchor 之前的整段 chunk，但不会丢掉“未被回答的
    // 查询”：前端只在 anchorCandidate() 非 null 时拍照，而它要求
    // received === written（terminalOutputSeqTracker.ts:109）——即 anchor 之前的
    // 每个字节都已写进 xterm、查询早已回过。所以被裁掉的查询必然是已回答的。
    let mut replay = ReplayBuffer::new(1024);
    replay.push("\x1b[6n"); // 已被前端解析并回复过
    replay.push("tail");
    let anchor = replay.pushed_seq - "tail".len() as u64;

    let outcome = replay.store_checkpoint(test_checkpoint(&replay, anchor));
    assert_eq!(
        outcome,
        StoreCheckpointOutcome::Accepted { anchor_seq: anchor }
    );
    // 查询被裁走了，但它对应的画面效果已烘进 photo，且回复早已送达
    assert_eq!(replay.recovery_snapshot().delta, "tail");
}

#[test]
fn replay_eviction_is_the_only_path_that_loses_query_sequences() {
    // 残余挂起窗口：查询字节之后又产生了超过 LIVE_REPLAY_MAX_BYTES 的输出时，
    // evict_front（:814）把它挤出窗口 —— 这是全链路唯一让字节永久消失的地方。
    // 触发条件苛刻（发查询的程序此时正阻塞、产不出这些字节，需要第二个生产者），
    // 但不为零；若要加固，打捞逻辑只需挂在 evict_front 这一处，而非每条丢弃路径。
    let mut replay = ReplayBuffer::new(8);
    replay.push("\x1b[6n");
    replay.push("0123456789");

    let recovery = replay.recovery_snapshot();
    assert!(
        !recovery.delta.contains("\x1b[6n"),
        "本测试用于记录 evict 会丢查询这一事实；行为若变化需同步更新 docs/71 §9.2 B-4"
    );
}

#[test]
fn anchoring_never_splits_chunks_across_anchor() {
    // anchor 落 chunk 边界（seq 按 chunk 累加）；跨界 chunk 整段保留
    // ——「丢弃只能整段」不变式。
    let mut replay = ReplayBuffer::new(1024);
    replay.push("abc");
    replay.push("defgh");
    // anchor = 3（第一段末尾）：裁 "abc" 留 "defgh"
    let outcome = replay.store_checkpoint(test_checkpoint(&replay, 3));
    assert_eq!(outcome, StoreCheckpointOutcome::Accepted { anchor_seq: 3 });
    assert_eq!(replay.recovery_snapshot().delta, "defgh");
    assert_eq!(replay.window_start_seq, 3);
}

#[test]
fn checkpoint_store_rejects_epoch_mismatch() {
    let mut replay = ReplayBuffer::new(1024);
    replay.push("hello");

    let mut cp = test_checkpoint(&replay, 5);
    cp.checkpoint_epoch = replay.epoch.wrapping_add(1);
    assert_eq!(
        replay.store_checkpoint(cp),
        StoreCheckpointOutcome::RejectedEpochMismatch
    );
    assert!(replay.recovery_snapshot().checkpoint.is_none());
}

#[test]
fn checkpoint_store_rejects_stale_anchor() {
    let mut replay = ReplayBuffer::new(1024);
    replay.push("hello");
    replay.push("world");
    assert_eq!(
        replay.store_checkpoint(test_checkpoint(&replay, 8)),
        StoreCheckpointOutcome::Accepted { anchor_seq: 8 }
    );

    // 等于现有锚点与小于现有锚点都算 stale。
    assert_eq!(
        replay.store_checkpoint(test_checkpoint(&replay, 8)),
        StoreCheckpointOutcome::RejectedStaleAnchor
    );
    assert_eq!(
        replay.store_checkpoint(test_checkpoint(&replay, 3)),
        StoreCheckpointOutcome::RejectedStaleAnchor
    );
}

#[test]
fn checkpoint_store_rejects_anchor_gap_after_front_drop() {
    let mut replay = ReplayBuffer::new(8);
    replay.push("1234");
    replay.push("5678");
    replay.push("90");
    // front-drop 丢掉 "1234"，窗口起点推到 4。
    assert_eq!(replay.window_start_seq, 4);

    assert_eq!(
        replay.store_checkpoint(test_checkpoint(&replay, 2)),
        StoreCheckpointOutcome::RejectedAnchorGap
    );
}

#[test]
fn checkpoint_store_rejects_future_anchor() {
    let mut replay = ReplayBuffer::new(1024);
    replay.push("hello");
    assert_eq!(
        replay.store_checkpoint(test_checkpoint(&replay, 6)),
        StoreCheckpointOutcome::RejectedFutureAnchor
    );
}

#[test]
fn checkpoint_store_rejects_oversized_photo() {
    let mut replay = ReplayBuffer::new(1024);
    replay.push("hello");
    let mut cp = test_checkpoint(&replay, 5);
    cp.snapshot_ansi = "x".repeat(CHECKPOINT_SNAPSHOT_MAX_BYTES + 1);
    assert_eq!(
        replay.store_checkpoint(cp),
        StoreCheckpointOutcome::RejectedTooLarge
    );
}

#[test]
fn recovery_snapshot_without_checkpoint_returns_full_window() {
    let mut replay = ReplayBuffer::new(8);
    replay.push("1234");
    replay.push("5678");
    replay.push("90");

    let recovery = replay.recovery_snapshot();
    assert!(recovery.checkpoint.is_none());
    assert_eq!(recovery.delta, "567890");
    assert_eq!(recovery.delta, replay.snapshot().data);
    assert_eq!(recovery.end_seq, 10);
    assert_eq!(recovery.buffer_mode, TerminalBufferMode::Normal);
}

#[test]
fn recovery_snapshot_reports_delta_geometry_and_resize_offsets() {
    let mut replay = ReplayBuffer::new(1024);
    replay.record_geometry(80, 24);
    replay.push("ab");
    // UTF-16 offset：「中」1 码元、emoji 2 码元，与字节数不同。
    replay.push("中😀");
    replay.record_geometry(120, 30);
    replay.push("cd");
    replay.record_geometry(100, 30);

    let recovery = replay.recovery_snapshot();
    assert_eq!(recovery.delta, "ab中😀cd");
    assert_eq!(
        recovery.delta_geometry,
        Some(TerminalGeometry { cols: 80, rows: 24 })
    );
    assert_eq!(
        recovery.delta_resizes,
        vec![
            TerminalDeltaResize {
                offset: 5,
                cols: 120,
                rows: 30
            },
            TerminalDeltaResize {
                offset: 7,
                cols: 100,
                rows: 30
            },
        ]
    );
}

#[test]
fn geometry_marks_follow_window_eviction_and_checkpoint_anchor() {
    let mut replay = ReplayBuffer::new(8);
    replay.record_geometry(80, 24);
    replay.push("1234");
    replay.record_geometry(90, 24);
    // 同 seq 连发只留最后一次；改回前一条尺寸时合并掉。
    replay.record_geometry(95, 24);
    replay.push("5678");
    replay.record_geometry(100, 40);
    replay.record_geometry(90, 24);
    replay.record_geometry(100, 40);
    replay.push("90");

    // 窗口前移到 4：起点尺寸取「≤ 4 的最后一条」= 95x24。
    let recovery = replay.recovery_snapshot();
    assert_eq!(recovery.delta, "567890");
    assert_eq!(
        recovery.delta_geometry,
        Some(TerminalGeometry { cols: 95, rows: 24 })
    );
    assert_eq!(
        recovery.delta_resizes,
        vec![TerminalDeltaResize {
            offset: 4,
            cols: 100,
            rows: 40
        }]
    );
    assert_eq!(replay.geometry_marks.len(), 2);

    // 照片锚在 8：delta 从 anchor 起算，起点尺寸 100x40，无窗口内 resize。
    assert_eq!(
        replay.store_checkpoint(test_checkpoint(&replay, 8)),
        StoreCheckpointOutcome::Accepted { anchor_seq: 8 }
    );
    let recovery = replay.recovery_snapshot();
    assert_eq!(recovery.delta, "90");
    assert_eq!(
        recovery.delta_geometry,
        Some(TerminalGeometry {
            cols: 100,
            rows: 40
        })
    );
    assert!(recovery.delta_resizes.is_empty());
}

#[test]
fn checkpoint_invalidated_when_front_drop_passes_anchor() {
    let mut replay = ReplayBuffer::new(8);
    replay.push("abcd");
    assert_eq!(
        replay.store_checkpoint(test_checkpoint(&replay, 4)),
        StoreCheckpointOutcome::Accepted { anchor_seq: 4 }
    );

    // 窗口起点推到 4 == anchor：照片仍有效（delta 无缝）。
    replay.push("efgh");
    replay.push("ijkl");
    assert_eq!(replay.window_start_seq, 4);
    let recovery = replay.recovery_snapshot();
    assert!(recovery.checkpoint.is_some());
    assert_eq!(recovery.delta, "efghijkl");

    // 窗口起点推过 anchor：照片作废，回落纯窗口 delta。
    replay.push("mnop");
    assert_eq!(replay.window_start_seq, 8);
    let recovery = replay.recovery_snapshot();
    assert!(recovery.checkpoint.is_none());
    assert_eq!(recovery.delta, "ijklmnop");
}

#[test]
fn checkpoint_invalidated_when_shrink_passes_anchor() {
    let mut replay = ReplayBuffer::new(1024);
    replay.push("abcd");
    replay.push("efgh");
    replay.push("ijkl");
    assert_eq!(
        replay.store_checkpoint(test_checkpoint(&replay, 4)),
        StoreCheckpointOutcome::Accepted { anchor_seq: 4 }
    );

    // dead 转移路径就是 shrink：先缩到 anchor 边界（仍有效）。
    replay.shrink(8);
    assert_eq!(replay.window_start_seq, 4);
    assert!(replay.recovery_snapshot().checkpoint.is_some());

    // 再缩推过 anchor：照片作废。
    replay.shrink(4);
    assert_eq!(replay.window_start_seq, 8);
    let recovery = replay.recovery_snapshot();
    assert!(recovery.checkpoint.is_none());
    assert_eq!(recovery.delta, "ijkl");
}

#[test]
fn checkpoint_epochs_are_unique_across_buffers() {
    let first = ReplayBuffer::new(1024);
    let second = ReplayBuffer::new(1024);
    assert_ne!(first.epoch, second.epoch);
}

#[test]
fn checkpoint_seeded_reassembly_matches_reference_stream() {
    // seeded table-driven 重组测试（评审修订 5：不引 proptest）。
    struct Lcg(u64);
    impl Lcg {
        fn next(&mut self) -> u64 {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            self.0 >> 33
        }
    }

    let mut rng = Lcg(0x5eed_2026);
    let mut replay = ReplayBuffer::new(16 * 1024);
    let mut reference = String::new();
    let mut anchor: Option<u64> = None;

    for round in 0..40 {
        let chunk_count = 1 + (rng.next() % 3) as usize;
        for _ in 0..chunk_count {
            // 偶发超大 chunk 触发 front-drop（可能推过锚点）。
            let len = if rng.next().is_multiple_of(7) {
                8 * 1024 + (rng.next() % 4096) as usize
            } else {
                1 + (rng.next() % 4096) as usize
            };
            let byte = b'a' + (rng.next() % 26) as u8;
            let chunk = String::from_utf8(vec![byte; len]).expect("ascii chunk");
            replay.push(&chunk);
            reference.push_str(&chunk);
        }

        // 随机时点拍照：anchor 取当时 pushed_seq（每轮至少 push 1 字节，
        // anchor 严格递增，必被接受）。
        if rng.next().is_multiple_of(3) {
            let anchor_seq = replay.pushed_seq;
            assert_eq!(
                replay.store_checkpoint(test_checkpoint(&replay, anchor_seq)),
                StoreCheckpointOutcome::Accepted { anchor_seq },
                "round {round}: photo at pushed_seq must be accepted"
            );
            anchor = Some(anchor_seq);
        }

        // seq 记账不变式。
        assert_eq!(replay.pushed_seq, reference.len() as u64, "round {round}");
        assert_eq!(
            replay.pushed_seq - replay.window_start_seq,
            replay.total_bytes as u64,
            "round {round}: window accounting"
        );

        let window_start = replay.window_start_seq as usize;
        // M3b-4 锚定后旧端点语义 = photo + 保留字节拼接串（画面完整）；
        // 无有效照片时仍是纯窗口。
        let photo_prefix = replay
            .checkpoint
            .as_ref()
            .filter(|cp| cp.anchor_seq >= replay.window_start_seq)
            .map(|cp| cp.snapshot_ansi.as_str())
            .unwrap_or("");
        assert_eq!(
            replay.snapshot().data,
            format!("{photo_prefix}{}", &reference[window_start..]),
            "round {round}: legacy snapshot == photo + window suffix"
        );

        let recovery = replay.recovery_snapshot();
        assert_eq!(recovery.end_seq, replay.pushed_seq, "round {round}");
        match (&recovery.checkpoint, anchor) {
            (Some(cp), Some(anchor_seq)) => {
                assert_eq!(cp.anchor_seq, anchor_seq, "round {round}");
                assert_eq!(
                    recovery.delta,
                    &reference[anchor_seq as usize..],
                    "round {round}: photo + delta 重组必须等于参考全流后缀"
                );
            }
            (None, stored) => {
                if let Some(anchor_seq) = stored {
                    assert!(
                        anchor_seq < replay.window_start_seq,
                        "round {round}: valid photo must be returned"
                    );
                    // 照片被 front-drop 推过锚点后失效，后续轮次按无照片对待。
                    anchor = None;
                }
                assert_eq!(
                    recovery.delta,
                    &reference[window_start..],
                    "round {round}: fallback delta == window"
                );
            }
            (Some(_), None) => {
                panic!("round {round}: photo returned before any was stored")
            }
        }
    }
}

#[test]
fn store_session_checkpoint_reaches_live_and_missing_sessions() {
    let (service, _temp_dir) = terminal_service_for_test();
    install_recording_session(&service, "session-cp", Arc::new(Mutex::new(Vec::new())));

    let epoch = {
        let sessions = service.sessions.lock().expect("sessions lock");
        let session = sessions.get("session-cp").expect("installed session");
        let mut replay = session.replay_buffer.lock().expect("replay lock");
        replay.push("hello");
        replay.epoch
    };

    let outcome = service
        .store_session_checkpoint(
            "session-cp",
            TerminalCheckpoint {
                checkpoint_epoch: epoch,
                anchor_seq: 5,
                snapshot_ansi: "PHOTO".to_string(),
                buffer_mode: TerminalBufferMode::Normal,
                cols: 80,
                rows: 24,
                checkpointed_at_ms: 0,
            },
        )
        .expect("store on live session");
    assert_eq!(outcome, StoreCheckpointOutcome::Accepted { anchor_seq: 5 });

    let recovery = service
        .get_session_recovery_snapshot("session-cp")
        .expect("recovery query")
        .expect("live session snapshot");
    assert!(recovery.checkpoint.is_some());
    assert_eq!(recovery.delta, "");
    assert_eq!(recovery.end_seq, 5);

    // 会话不存在：store 报 NotFound，get 返回 None。
    let error = service
        .store_session_checkpoint(
            "missing",
            TerminalCheckpoint {
                checkpoint_epoch: epoch,
                anchor_seq: 0,
                snapshot_ansi: String::new(),
                buffer_mode: TerminalBufferMode::Normal,
                cols: 80,
                rows: 24,
                checkpointed_at_ms: 0,
            },
        )
        .expect_err("missing session must error");
    assert_eq!(error.code(), Some("NOT_FOUND"));
    assert!(service
        .get_session_recovery_snapshot("missing")
        .expect("missing query")
        .is_none());
}

#[test]
fn checkpoint_methods_reach_dead_buffers() {
    let (service, _temp_dir) = terminal_service_for_test();
    let replay_buffer = Arc::new(Mutex::new(ReplayBuffer::new(1024)));
    let epoch = {
        let mut replay = replay_buffer.lock().expect("replay lock");
        replay.push("bye");
        replay.epoch
    };
    service
        .dead_buffers
        .lock()
        .expect("dead_buffers lock")
        .insert(
            "session-dead".to_string(),
            DeadBufferEntry {
                output_buffer: Arc::new(Mutex::new(OutputBuffer::new(10, 1024))),
                replay_buffer,
                created_at: Instant::now(),
                exit_code: Arc::new(Mutex::new(Some(0))),
                pid: None,
                last_output_at: 0,
            },
        );

    let outcome = service
        .store_session_checkpoint(
            "session-dead",
            TerminalCheckpoint {
                checkpoint_epoch: epoch,
                anchor_seq: 3,
                snapshot_ansi: "PHOTO".to_string(),
                buffer_mode: TerminalBufferMode::Normal,
                cols: 80,
                rows: 24,
                checkpointed_at_ms: 0,
            },
        )
        .expect("store on dead session");
    assert_eq!(outcome, StoreCheckpointOutcome::Accepted { anchor_seq: 3 });

    let recovery = service
        .get_session_recovery_snapshot("session-dead")
        .expect("recovery query")
        .expect("dead session snapshot");
    assert!(recovery.checkpoint.is_some());
    assert_eq!(recovery.delta, "");
    assert_eq!(recovery.end_seq, 3);
}

// --- M3b-2: 补拍扫描（needs_checkpoint / sessions_needing_checkpoint） ---

#[test]
fn needs_checkpoint_requires_valid_photo_and_threshold_excess() {
    let mut replay = ReplayBuffer::new(1024);
    replay.push("12345");

    // 无照片不催——首拍由前端边沿触发。
    assert!(!replay.needs_checkpoint(0));

    assert_eq!(
        replay.store_checkpoint(test_checkpoint(&replay, 5)),
        StoreCheckpointOutcome::Accepted { anchor_seq: 5 }
    );
    // 锚点即最新：无新增字节，不催。
    assert!(!replay.needs_checkpoint(0));

    replay.push("abc");
    // 差 3 字节：阈值 3 不催（严格大于），阈值 2 催。
    assert!(!replay.needs_checkpoint(3));
    assert!(replay.needs_checkpoint(2));
}

#[test]
fn needs_checkpoint_false_after_window_pushes_past_anchor() {
    let mut replay = ReplayBuffer::new(8);
    replay.push("1234");
    assert_eq!(
        replay.store_checkpoint(test_checkpoint(&replay, 4)),
        StoreCheckpointOutcome::Accepted { anchor_seq: 4 }
    );
    // anchor == 窗口起点仍有效（delta 从锚点起完整保留），此时该催。
    replay.push("5678");
    replay.push("90ab");
    assert!(replay.needs_checkpoint(0));
    // front-drop 真正推过锚点 → 照片作废 → 回到"无照片不催"。
    replay.push("cdef");
    assert!(!replay.needs_checkpoint(0));
}

#[test]
fn sessions_needing_checkpoint_scans_active_sessions_only() {
    let (service, _temp_dir) = terminal_service_for_test();
    install_recording_session(&service, "session-hot", Arc::new(Mutex::new(Vec::new())));
    install_recording_session(&service, "session-cold", Arc::new(Mutex::new(Vec::new())));

    {
        let sessions = service.sessions.lock().expect("sessions lock");
        let hot = sessions.get("session-hot").expect("hot session");
        let mut replay = hot.replay_buffer.lock().expect("replay lock");
        replay.push("base");
        let cp = test_checkpoint(&replay, 4);
        assert_eq!(
            replay.store_checkpoint(cp),
            StoreCheckpointOutcome::Accepted { anchor_seq: 4 }
        );
        replay.push("lots-of-new-bytes");
        // cold：有输出但没有照片 → 不该被催。
        let cold = sessions.get("session-cold").expect("cold session");
        cold.replay_buffer
            .lock()
            .expect("cold replay lock")
            .push("plenty of output without a photo");
    }

    assert_eq!(
        service.sessions_needing_checkpoint(8),
        vec!["session-hot".to_string()]
    );
    // 阈值大于差值：谁都不催。
    assert!(service.sessions_needing_checkpoint(1024).is_empty());
}

/// 阈值语义是**严格大于**，且该语义必须一路传到 service 层。
///
/// ReplayBuffer 那层已有对照用例，但 service 是 daemon 周期扫描真正调的入口；
/// 若这里的比较写成 `>=`，每轮扫描都会把"差值恰好等于阈值"的会话算进候选，
/// 而重拍后差值归零、再涨回同一水位又被算进去——形成稳态的重复催拍。
/// 前端每 60s（节流下限）被迫做一次全屏序列化，纯属白烧 CPU。
#[test]
fn sessions_needing_checkpoint_threshold_is_strictly_greater() {
    let (service, _temp_dir) = terminal_service_for_test();
    install_recording_session(&service, "session-1", Arc::new(Mutex::new(Vec::new())));

    {
        let sessions = service.sessions.lock().expect("sessions lock");
        let session = sessions.get("session-1").expect("session");
        let mut replay = session.replay_buffer.lock().expect("replay lock");
        replay.push("base");
        let cp = test_checkpoint(&replay, 4);
        assert_eq!(
            replay.store_checkpoint(cp),
            StoreCheckpointOutcome::Accepted { anchor_seq: 4 }
        );
        replay.push("abc"); // 锚点之后恰好 3 字节
    }

    assert!(
        service.sessions_needing_checkpoint(3).is_empty(),
        "差值 == 阈值不该催（严格大于）；写成 >= 会造成稳态重复催拍"
    );
    assert_eq!(
        service.sessions_needing_checkpoint(2),
        vec!["session-1".to_string()],
        "差值 > 阈值必须催"
    );
}

// --- strip_ansi_escapes 单元测试 ---

#[test]
fn test_strip_ansi_escapes() {
    let cases = [
        // 纯文本
        ("hello world", "hello world"),
        // ESC[38;5;14m (256色前景) + ">" + ESC[0m (重置)
        ("\x1b[38;5;14m>\x1b[0m", ">"),
        // Claude Code ink UI 实际输出的 ">" 提示符
        (
            "\x1b[?25l\x1b[2K\x1b[G\x1b[38;5;14m>\x1b[0m \x1b[?25h",
            "> ",
        ),
        // OSC 序列：ESC]0;title BEL
        ("\x1b]0;window title\x07some text", "some text"),
        // OSC 序列以 ST (ESC\) 终止
        ("\x1b]0;title\x1b\\text", "text"),
        // 混合
        (
            "\x1b[1mBold\x1b[0m \x1b[32mGreen\x1b[0m Normal",
            "Bold Green Normal",
        ),
    ];
    for (input, expected) in cases {
        assert_eq!(strip_ansi_escapes(input), expected, "input: {input:?}");
    }
}

// --- infer_status 增强测试 ---

#[test]
fn test_infer_status_waiting_input() {
    let cases = [
        // 显式 Y/n 确认
        "Continue? [Y/n]",
        // Claude Code ink UI 渲染的 ">" 提示符（含 ANSI 转义）
        "\x1b[?25l\x1b[2K\x1b[G\x1b[38;5;14m>\x1b[0m \x1b[?25h",
        // 剥离 ANSI 后只剩 ">"
        ">",
        "user@host:~$ ",
        "Do you want to continue?",
        // Cursor workspace trust
        "Workspace Trust\nTrust this workspace to enable agent tools?\n  [a] Trust",
        // Cursor run everything
        "Shell command needs approval\n  npm test\n  [y] Allow  [tab] allowlist  [shift+tab] Run Everything",
    ];
    for raw in cases {
        assert_eq!(
            infer_status(raw),
            SessionStatus::WaitingInput,
            "raw: {raw:?}"
        );
    }
}

#[test]
fn test_infer_status_non_waiting() {
    let cases = [
        ("", SessionStatus::Active),
        ("Still working\nThinking...", SessionStatus::Thinking),
        (
            "Calling tool Shell\nrunning tool: Bash",
            SessionStatus::ToolRunning,
        ),
        // 普通工作输出不应被 Cursor chrome 短语误判
        (
            "compiling cursor module...\nrunning tests",
            SessionStatus::Active,
        ),
    ];
    for (raw, expected) in cases {
        assert_eq!(infer_status(raw), expected, "raw: {raw:?}");
    }
}

// --- strip_conpty_artifacts 单元测试 (不依赖 cfg(windows)) ---

#[test]
fn test_strip_conpty_artifacts() {
    let cat = |parts: &[&[u8]]| parts.concat();
    let cases: Vec<(&str, Vec<u8>, Vec<u8>)> = vec![
        // 模式 A: \x08 <char> \x1b[7m <space>
        // 实际场景: ConPTY 光标重绘 → 退格 + 重绘字符 '2' + 反显空格
        (
            "pattern A should be fully stripped",
            b"\x08\x32\x1b\x5b\x37\x6d\x20".to_vec(),
            vec![],
        ),
        // 有效数据 + 模式 A + 有效数据
        (
            "pattern A with surrounding data",
            cat(&[b"hello", b"\x08\x32\x1b\x5b\x37\x6d\x20", b"world"]),
            b"helloworld".to_vec(),
        ),
        // 模式 D: style-only 空闲帧
        (
            "pattern D (style-only) should be stripped",
            CONPTY_STYLE_ONLY.to_vec(),
            vec![],
        ),
        // 光标重绘: \x1b[27m + \x08 '2' \x1b[7m ' '
        // \x1b[27m 不再被剥离（它是合法的 SGR "关闭反显"），模式 A 仍会被剥离
        (
            "ESC[27m should pass through, only pattern A stripped",
            cat(&[b"\x1b\x5b\x32\x37\x6d", b"\x08\x32\x1b\x5b\x37\x6d\x20"]),
            b"\x1b[27m".to_vec(),
        ),
        (
            "normal data preserved",
            b"echo hello world\r\n".to_vec(),
            b"echo hello world\r\n".to_vec(),
        ),
        // ESC[21;6H + '2' + \x1b[7m + ' ' + style-only
        // \x1b[7m + ' ' 不再被剥离（合法 SGR 反显+空格），模式 D 仍会被剥离
        (
            "CSI with cursor style suffix",
            cat(&[b"\x1b[21;6H2", b"\x1b\x5b\x37\x6d\x20", CONPTY_STYLE_ONLY]),
            b"\x1b[21;6H2\x1b[7m ".to_vec(),
        ),
        // 多个伪影连续出现，\x1b[27m 透传，模式 A 剥离
        (
            "multiple artifacts in sequence",
            cat(&[
                b"\x1b\x5b\x32\x37\x6d",
                b"\x08\x61\x1b\x5b\x37\x6d\x20",
                b"\x1b\x5b\x32\x37\x6d",
                b"\x08\x62\x1b\x5b\x37\x6d\x20",
            ]),
            b"\x1b[27m\x1b[27m".to_vec(),
        ),
        // 合法反显序列不应被破坏：\x1b[7m text \x1b[27m
        // 这是 vim/less/htop 等 TUI 应用的标准用法
        (
            "legitimate reverse video sequences must pass through unchanged",
            b"\x1b[7m highlighted text \x1b[27m normal text".to_vec(),
            b"\x1b[7m highlighted text \x1b[27m normal text".to_vec(),
        ),
    ];
    for (label, input, expected) in cases {
        assert_eq!(strip_conpty_artifacts(&input), expected, "{label}");
    }
}

// --- trailing_partial_len 单元测试 ---

#[test]
fn test_trailing_partial_len() {
    let cases: [(&[u8], usize); 4] = [
        (b"hello", 0),
        // 末尾是 \x1b — 可能是模式 B/C/D 的开头
        (b"hello\x1b", 1),
        // 末尾 \x08 — 模式 A 的开头
        (b"hello\x08", 1),
        // 末尾 \x1b[39m — 模式 D 的前 5 字节
        (b"data\x1b\x5b\x33\x39\x6d", 5),
    ];
    for (input, expected) in cases {
        assert_eq!(trailing_partial_len(input), expected, "input: {input:?}");
    }
}

// --- UTF-8 安全处理测试 ---

#[test]
fn test_utf8_safe_complete_chunks() {
    let cases: [(&[u8], &str); 3] = [
        (b"hello", "hello"),
        ("你好".as_bytes(), "你好"),
        // GBK 输出解码
        (b"\xd6\xd0\xce\xc4 ABC", "中文 ABC"),
    ];
    for (input, expected) in cases {
        let mut carry = Vec::new();
        let result = utf8_safe_process(input, &mut carry);
        assert_eq!(result, Some(expected.to_string()));
        assert!(carry.is_empty());
    }
}

#[test]
fn test_utf8_safe_split_chunks() {
    // UTF-8 多字节被拆开
    let mut carry = Vec::new();
    let full = "你".as_bytes(); // 3 bytes: E4 BD A0
                                // 只发送前 2 字节
    let result1 = utf8_safe_process(&full[..2], &mut carry);
    assert_eq!(result1, None);
    assert_eq!(carry.len(), 2);
    // 发送剩余 1 字节
    let result2 = utf8_safe_process(&full[2..], &mut carry);
    assert_eq!(result2, Some("你".to_string()));
    assert!(carry.is_empty());

    // GBK 双字节被拆开
    let mut carry = Vec::new();
    let result1 = utf8_safe_process(b"\xd6", &mut carry);
    assert_eq!(result1, None);
    assert_eq!(carry, b"\xd6");
    let result2 = utf8_safe_process(b"\xd0\xce\xc4", &mut carry);
    assert_eq!(result2, Some("中文".to_string()));
    assert!(carry.is_empty());
}

// --- sanitize_windows_output 集成测试 (cfg(windows)) ---

#[test]
#[cfg(windows)]
fn test_sanitize_strips_cursor_style() {
    // \x1b[7m + 空格 现在透传，模式 D 仍被剥离
    let mut state = WindowsOutputSanitizeState::default();
    let chunk = b"\x1b[21;6H2\x1b[7m \x1b[39m\x1b[49m\x1b[59m\x1b[0m\x1b[?25l";
    let output = sanitize_windows_output(chunk, &mut state, false);
    assert_eq!(output, b"\x1b[21;6H2\x1b[7m ");
}

#[test]
#[cfg(windows)]
fn test_sanitize_drops_style_noise() {
    let mut state = WindowsOutputSanitizeState::default();
    let output = sanitize_windows_output(CONPTY_STYLE_ONLY, &mut state, false);
    assert!(output.is_empty());
}

#[test]
#[cfg(windows)]
fn test_sanitize_disabled() {
    let mut state = WindowsOutputSanitizeState::default();
    let output = sanitize_windows_output(CONPTY_STYLE_ONLY, &mut state, true);
    assert_eq!(output, CONPTY_STYLE_ONLY);
}

#[test]
#[cfg(windows)]
fn test_sanitize_cross_chunk_artifacts() {
    let mut state = WindowsOutputSanitizeState::default();
    // 模式 D 被拆分到两个 chunk，\x1b[7m + 空格 现在透传
    let part1 = b"abc\x1b[7m \x1b[39m\x1b[49m";
    let part2 = b"\x1b[59m\x1b[0m\x1b[?25l";

    let out1 = sanitize_windows_output(part1, &mut state, false);
    let out2 = sanitize_windows_output(part2, &mut state, false);

    assert_eq!(out1, b"abc\x1b[7m ");
    assert!(out2.is_empty());
}

#[test]
#[cfg(windows)]
fn test_sanitize_cursor_redraw_with_variable_char() {
    // \x1b[27m 现在透传（合法 SGR），模式 A 仍被剥离
    let mut state = WindowsOutputSanitizeState::default();

    // 第一个 chunk: \x1b[27m — 透传
    let out = sanitize_windows_output(b"\x1b[27m", &mut state, false);
    assert_eq!(out, b"\x1b[27m");

    // 第二个 chunk: \x08 '2' \x1b[7m ' ' (模式 A) — 剥离
    let out = sanitize_windows_output(b"\x08\x32\x1b\x5b\x37\x6d\x20", &mut state, false);
    assert!(
        out.is_empty(),
        "cursor redraw with variable char '2' should be fully stripped"
    );
}

#[test]
#[cfg(windows)]
fn test_sanitize_repeated_cursor_redraw_no_leak() {
    // 模拟 ConPTY 对单次按键发送两轮光标重绘
    // \x1b[27m 透传，模式 A 剥离
    let mut state = WindowsOutputSanitizeState::default();

    // 第一轮
    let out = sanitize_windows_output(b"\x1b[27m", &mut state, false);
    assert_eq!(out, b"\x1b[27m");
    let out = sanitize_windows_output(b"\x08\x6b\x1b\x5b\x37\x6d\x20", &mut state, false);
    assert!(out.is_empty(), "first cursor redraw 'k' should be stripped");

    // 第二轮（重复）
    let out = sanitize_windows_output(b"\x1b[27m", &mut state, false);
    assert_eq!(out, b"\x1b[27m");
    let out = sanitize_windows_output(b"\x08\x6b\x1b\x5b\x37\x6d\x20", &mut state, false);
    assert!(
        out.is_empty(),
        "repeated cursor redraw 'k' should also be stripped"
    );
}

#[test]
#[cfg(windows)]
fn test_sanitize_real_data_with_valid_content() {
    // 有效 CSI 定位 + 字符 + \x1b[7m 空格（透传）+ 模式 D（剥离）
    let mut state = WindowsOutputSanitizeState::default();
    let mut chunk = Vec::new();
    chunk.extend_from_slice(b"\x1b[21;6H2"); // 有效：光标移动 + 字符 '2'
    chunk.extend_from_slice(b"\x1b\x5b\x37\x6d\x20"); // 合法 SGR 7 + 空格 — 透传
    chunk.extend_from_slice(CONPTY_STYLE_ONLY); // 模式 D — 剥离
    let output = sanitize_windows_output(&chunk, &mut state, false);
    assert_eq!(
        output, b"\x1b[21;6H2\x1b[7m ",
        "valid CSI + SGR preserved, only style-only frame stripped"
    );
}

// --- detect_shells 测试 ---

#[test]
fn test_detect_shells_not_empty() {
    let shells = detect_shells();
    assert!(!shells.is_empty(), "should detect at least one shell");
}

#[test]
fn test_detects_ssh_password_prompt() {
    assert!(looks_like_ssh_password_prompt(
        "dev@devbox.local's password: "
    ));
    assert!(!looks_like_ssh_password_prompt(
        "Enter passphrase for key '/tmp/id_ed25519': "
    ));
    assert_eq!(ssh_password_response("secret"), b"secret\r");
}

#[test]
fn temporary_ssh_password_is_available_to_terminal_auto_response() {
    let (service, _temp_dir) = terminal_service_for_test();
    service
        .ssh_credential_service
        .store_temporary_password("m1", "temporary-secret");
    let ssh = SshConnectionInfo {
        host: "example.com".to_string(),
        port: 22,
        user: Some("dev".to_string()),
        remote_path: "/root".to_string(),
        identity_file: None,
        machine_id: Some("m1".to_string()),
        auth_method: Some(crate::models::AuthMethod::Password),
    };

    let runtime = service
        .prepare_ssh_auth_runtime(Some(&ssh))
        .expect("prepare SSH auth")
        .expect("password runtime");
    assert_eq!(
        runtime.lock().expect("SSH auth runtime").saved_password,
        "temporary-secret"
    );
}

/// 分层原生配置的 Codex `-c` 叶子也随 SSH 远端命令带过去（逐个转义），其他 CLI 不带。
#[test]
fn ssh_remote_command_appends_native_codex_config_args() {
    let ssh = SshConnectionInfo {
        host: "example.com".to_string(),
        port: 22,
        user: Some("dev".to_string()),
        remote_path: "~".to_string(),
        identity_file: None,
        machine_id: None,
        auth_method: None,
    };
    let native = HashMap::from([(
        cc_cli_adapters::NATIVE_CODEX_CONFIG_OPTION.to_string(),
        serde_json::json!(["service_tier=\"fast\""]),
    )]);
    let (command, _) = ssh_remote_command(
        &ssh,
        CliTool::Codex,
        &HashMap::new(),
        None,
        false,
        &HashMap::new(),
        true,
        &native,
    );
    assert!(
        command.ends_with("'-c' 'service_tier=\"fast\"'"),
        "{command}"
    );
    let (claude, _) = ssh_remote_command(
        &ssh,
        CliTool::Claude,
        &HashMap::new(),
        None,
        false,
        &HashMap::new(),
        true,
        &native,
    );
    assert!(!claude.contains("service_tier"), "{claude}");
}

/// 引号里的 `~` 不会展开：`~/x` 要改写成 `$HOME`，否则远端报目录不存在。
#[test]
fn ssh_remote_command_enters_home_relative_directories() {
    let command = |cli_tool: CliTool, remote_path: &str| {
        let ssh = SshConnectionInfo {
            remote_path: remote_path.to_string(),
            ..ssh_home_target()
        };
        let none = HashMap::new();
        ssh_remote_command(
            &ssh,
            cli_tool,
            &none,
            None,
            false,
            &none,
            true,
            &HashMap::new(),
        )
        .0
    };
    for (path, expected) in [
        ("~/my app", "cd \"$HOME\"/'my app' && exec claude"),
        ("/srv/app", "cd '/srv/app' && exec claude"),
        ("~", "exec claude"),
    ] {
        assert_eq!(command(CliTool::Claude, path), expected);
    }
    // `~` 只能出现在 cd 里并被展开；作为参数传给 CLI 时是字面值，指不到目录。
    for cli_tool in CliTool::ALL {
        let line = command(*cli_tool, "~/my app");
        assert!(!line.contains('~'), "{cli_tool:?}: {line}");
    }
}

/// SSH 远端只导出五个非路径并行度键，`${K:-v}` 形式让远端 profile 已设的值优先；
/// `RIPGREP_CONFIG_PATH` 是宿主路径，绝不能出现在远端命令里。
#[test]
fn ssh_remote_command_exports_portable_perf_env_only_when_unset() {
    let ssh = SshConnectionInfo {
        host: "example.com".to_string(),
        port: 22,
        user: Some("dev".to_string()),
        remote_path: "/srv/app".to_string(),
        identity_file: None,
        machine_id: None,
        auth_method: None,
    };
    let plan = crate::utils::perf_env::plan_perf_env(
        &crate::models::settings::PerformanceSettings::default(),
        32,
        Some(PathBuf::from(r"C:\data\runtime\rgrc")),
    );
    let mut session_env = HashMap::new();
    crate::utils::perf_env::apply_perf_env_with(&mut session_env, &plan, |_| false);

    let (command, _) = ssh_remote_command(
        &ssh,
        CliTool::Claude,
        &HashMap::new(),
        None,
        false,
        &session_env,
        true,
        &HashMap::new(),
    );

    assert!(
        command.contains("export CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS:-'24'}"),
        "{command}"
    );
    assert!(
        command.contains("export MAKEFLAGS=${MAKEFLAGS:-'-j24'}"),
        "{command}"
    );
    assert!(!command.contains("RIPGREP_CONFIG_PATH"), "{command}");
    assert!(command.contains("cd '/srv/app'"), "{command}");
    assert!(command.ends_with("exec claude"), "{command}");

    let (plain, _) = ssh_remote_command(
        &ssh,
        CliTool::Claude,
        &HashMap::new(),
        None,
        false,
        &HashMap::new(),
        true,
        &HashMap::new(),
    );
    assert!(!plain.contains("CARGO_BUILD_JOBS"), "{plain}");
}

/// 应用内 SSH2 通道：供应商凭证一个字都不进远端命令行，全部交给带外环境文件；
/// CLI 用 exec 替换 shell，会话期间进程表里不留这条命令。
#[test]
fn ssh_remote_command_keeps_provider_secrets_out_of_argv() {
    let ssh = SshConnectionInfo {
        host: "example.com".to_string(),
        port: 22,
        user: Some("dev".to_string()),
        remote_path: "/srv/app".to_string(),
        identity_file: None,
        machine_id: None,
        auth_method: None,
    };
    let provider_env = HashMap::from([
        (
            "ANTHROPIC_AUTH_TOKEN".to_string(),
            "sk-test-secret".to_string(),
        ),
        (
            "ANTHROPIC_BASE_URL".to_string(),
            "https://relay.example".to_string(),
        ),
    ]);

    let (command, secrets) = ssh_remote_command(
        &ssh,
        CliTool::Claude,
        &provider_env,
        None,
        false,
        &HashMap::new(),
        true,
        &HashMap::new(),
    );
    assert!(!command.contains("sk-test-secret"), "{command}");
    assert!(!command.contains("ANTHROPIC_AUTH_TOKEN"), "{command}");
    assert!(command.ends_with("exec claude"), "{command}");
    assert_eq!(
        secrets,
        vec![
            (
                "ANTHROPIC_AUTH_TOKEN".to_string(),
                "sk-test-secret".to_string()
            ),
            (
                "ANTHROPIC_BASE_URL".to_string(),
                "https://relay.example".to_string()
            ),
        ]
    );

    // 系统 ssh 回退没有第二条通道：只能内联（托管供应商在该路径已被 create_session 拒绝）
    let (inline, none) = ssh_remote_command(
        &ssh,
        CliTool::Claude,
        &provider_env,
        None,
        false,
        &HashMap::new(),
        false,
        &HashMap::new(),
    );
    assert!(none.is_empty());
    assert!(inline.contains("export ANTHROPIC_BASE_URL="), "{inline}");

    // 纯 shell 会话本身就是 exec，不能叠成 `exec exec`
    let (shell, _) = ssh_remote_command(
        &ssh,
        CliTool::None,
        &HashMap::new(),
        None,
        false,
        &HashMap::new(),
        true,
        &HashMap::new(),
    );
    assert!(shell.ends_with("exec $SHELL -l"), "{shell}");
    assert!(!shell.contains("exec exec"), "{shell}");
}

#[test]
fn test_normalize_prompt_text_strips_ansi() {
    assert_eq!(
        normalize_prompt_text("\x1b[31mPassword:\x1b[0m\r"),
        "Password:\n"
    );
}

#[test]
fn test_ssh_session_options_include_keepalive_and_timeout() {
    let mut args = vec!["-tt".to_string()];
    append_ssh_session_options(&mut args);

    assert!(args
        .windows(2)
        .any(|pair| pair[0] == "-o" && pair[1] == "ConnectTimeout=10"));
    assert!(args
        .windows(2)
        .any(|pair| pair[0] == "-o" && pair[1] == "ServerAliveInterval=15"));
    assert!(args
        .windows(2)
        .any(|pair| pair[0] == "-o" && pair[1] == "ServerAliveCountMax=2"));
    assert!(args
        .windows(2)
        .any(|pair| pair[0] == "-o" && pair[1] == "TCPKeepAlive=yes"));
}

#[test]
fn provider_launch_command_overrides_the_global_launcher_for_its_cli() {
    use super::launch_options::effective_executable_override;
    let mut provider = Provider {
        id: "wrapped".to_string(),
        ..Provider::default()
    };
    provider
        .launch_commands
        .insert("claude".to_string(), " claude-wrapper ".to_string());

    assert_eq!(
        effective_executable_override(None, Some(&provider), "claude", Some("global-claude")),
        Some("claude-wrapper".to_string())
    );
    // 别的 CLI 不受影响，退回全局覆盖 / 默认命令。
    assert_eq!(
        effective_executable_override(None, Some(&provider), "codex", Some("global-codex")),
        Some("global-codex".to_string())
    );
    assert_eq!(
        effective_executable_override(None, Some(&provider), "codex", None),
        None
    );
    // 运行配置上的启动命令最优先。
    let profile: crate::models::LaunchProfile = serde_json::from_value(serde_json::json!({
        "id": "p", "name": "p", "createdAt": "", "updatedAt": "",
        "launchCommands": { "claude": "profile-wrapper" }
    }))
    .unwrap();
    assert_eq!(
        effective_executable_override(
            Some(&profile),
            Some(&provider),
            "claude",
            Some("global-claude")
        ),
        Some("profile-wrapper".to_string())
    );
    assert_eq!(
        effective_executable_override(None, None, "claude", Some("global-claude")),
        Some("global-claude".to_string())
    );
}
