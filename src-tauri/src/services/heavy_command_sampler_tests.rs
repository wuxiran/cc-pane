use super::*;

fn sample(id: &str, cpu: f32, mem: u64) -> SessionSample {
    SessionSample {
        session_id: id.into(),
        cpu_percent: cpu,
        memory_bytes: mem,
        heaviest_command: Some("rustc --crate-name foo --token=SECRET".into()),
    }
}

#[test]
fn idle_machine_never_samples_tree_and_counts_idle_ticks() {
    let mut machine = SamplerStateMachine::new();
    let t0 = Instant::now();
    for i in 0..120 {
        let decision = machine.on_cpu_sample(30.0, t0 + Duration::from_secs(i * 5));
        assert_eq!(decision, TickDecision::Idle);
    }
    assert_eq!(machine.stats.tree_samples, 0);
    assert_eq!(machine.stats.idle_ticks, 120);
    assert!(!machine.armed());
    assert_eq!(machine.interval(), IDLE_INTERVAL);
}

#[test]
fn arms_after_two_high_samples_and_disarms_after_hold_without_episodes() {
    let mut machine = SamplerStateMachine::new();
    let t0 = Instant::now();
    assert_eq!(machine.on_cpu_sample(70.0, t0), TickDecision::Idle);
    assert_eq!(
        machine.on_cpu_sample(70.0, t0 + Duration::from_secs(5)),
        TickDecision::SampleTree
    );
    assert!(machine.armed());
    assert_eq!(machine.interval(), ARMED_INTERVAL);

    // 50%：在滞回带里，保持武装
    let t = t0 + Duration::from_secs(7);
    assert_eq!(machine.on_cpu_sample(50.0, t), TickDecision::SampleTree);
    // <45% 但不足 20 s：仍武装
    let t = t + Duration::from_secs(2);
    assert_eq!(machine.on_cpu_sample(30.0, t), TickDecision::SampleTree);
    let t = t + Duration::from_secs(10);
    assert_eq!(machine.on_cpu_sample(30.0, t), TickDecision::SampleTree);
    // 满 20 s → 解除
    let t = t + Duration::from_secs(10);
    assert_eq!(machine.on_cpu_sample(30.0, t), TickDecision::Idle);
    assert!(!machine.armed());
}

#[test]
fn episode_opens_after_hold_tracks_peaks_and_closes_with_redacted_command() {
    let mut machine = SamplerStateMachine::new();
    let t0 = Instant::now();
    machine.on_cpu_sample(90.0, t0);
    machine.on_cpu_sample(90.0, t0 + Duration::from_secs(5));

    let mut t = t0 + Duration::from_secs(5);
    // 5 s 内：只是候选，不开 episode、不发事件
    let events = machine.on_tree(&[sample("s1", 250.0, 500)], t);
    assert!(events.is_empty());
    t += Duration::from_secs(2);
    assert!(machine.on_tree(&[sample("s1", 300.0, 500)], t).is_empty());
    t += Duration::from_secs(3);
    let events = machine.on_tree(&[sample("s1", 400.0, 3 * 1024 * 1024 * 1024)], t);
    assert_eq!(events.len(), 1);
    assert!(matches!(&events[0], EpisodeEvent::Usage(p) if p.active && p.session_id == "s1"));
    assert_eq!(machine.stats.open_episodes, 1);

    // 继续重：累加 cpu_seconds（400% × 2 s = 8 s）
    t += Duration::from_secs(2);
    machine.on_tree(&[sample("s1", 400.0, 100)], t);
    // 降下来但未满 10 s：徽标仍亮
    t += Duration::from_secs(2);
    let events = machine.on_tree(&[sample("s1", 10.0, 100)], t);
    assert!(matches!(&events[0], EpisodeEvent::Usage(p) if p.active));
    t += Duration::from_secs(10);
    let events = machine.on_tree(&[sample("s1", 5.0, 100)], t);
    assert_eq!(events.len(), 2);
    let EpisodeEvent::Closed(episode) = &events[0] else {
        panic!("expected Closed, got {:?}", events[0]);
    };
    assert_eq!(episode.session_id, "s1");
    assert_eq!(episode.peak_cpu_pct, 400.0);
    assert_eq!(episode.peak_mem_bytes, 3 * 1024 * 1024 * 1024);
    assert!(
        episode.cpu_seconds > 8.0,
        "cpu_seconds={}",
        episode.cpu_seconds
    );
    assert_eq!(episode.cmd_normalized, "rustc");
    assert!(!episode.cmd_redacted.contains("SECRET"));
    assert!(episode.ended_at >= episode.started_at);
    assert!(matches!(&events[1], EpisodeEvent::Usage(p) if !p.active));
    assert_eq!(machine.stats.open_episodes, 0);
    assert_eq!(machine.stats.closed_episodes, 1);
    assert_eq!(machine.stats.tree_samples, 6);
}

#[test]
fn open_episode_blocks_disarm_and_vanished_session_closes_immediately() {
    let mut machine = SamplerStateMachine::new();
    let t0 = Instant::now();
    machine.on_cpu_sample(90.0, t0);
    machine.on_cpu_sample(90.0, t0 + Duration::from_secs(5));
    let mut t = t0 + Duration::from_secs(5);
    machine.on_tree(&[sample("s1", 0.0, 4 * 1024 * 1024 * 1024)], t);
    t += Duration::from_secs(5);
    let events = machine.on_tree(&[sample("s1", 0.0, 4 * 1024 * 1024 * 1024)], t);
    assert_eq!(events.len(), 1, "memory-only episode opens too");

    // 整机 CPU 低于 45% 超过 20 s，但 episode 开着 → 不解除
    for i in 1..=6 {
        let decision = machine.on_cpu_sample(10.0, t + Duration::from_secs(i * 5));
        assert_eq!(decision, TickDecision::SampleTree);
    }
    assert!(machine.armed());

    // 会话消失 → 立即封账 + active:false
    t += Duration::from_secs(30);
    let events = machine.on_tree(&[], t);
    assert_eq!(events.len(), 2);
    assert!(matches!(&events[0], EpisodeEvent::Closed(_)));
    assert!(matches!(&events[1], EpisodeEvent::Usage(p) if !p.active));
    assert_eq!(machine.stats.open_episodes, 0);
}

/// 武装但没有一个受管会话：不枚举进程树（闭包零调用）；有开着的 episode 时仍喂空样本封账。
#[test]
fn armed_tick_with_no_roots_takes_no_snapshot() {
    use std::cell::Cell;
    let mut machine = SamplerStateMachine::new();
    let t0 = Instant::now();
    machine.on_cpu_sample(90.0, t0);
    assert_eq!(
        machine.on_cpu_sample(90.0, t0 + Duration::from_secs(5)),
        TickDecision::SampleTree
    );
    let snapshots = Cell::new(0usize);
    let snapshot = |_: &[ManagedSessionRoot]| {
        snapshots.set(snapshots.get() + 1);
        Vec::new()
    };
    let (sessions, events) = sample_tree_step(&mut machine, &[], t0, snapshot);
    assert!(sessions.is_empty() && events.is_empty());
    assert_eq!(snapshots.get(), 0, "no roots → no process-table walk");
    assert_eq!(machine.stats.tree_samples, 0);
    assert_eq!(machine.stats.idle_ticks, 2, "counted as an idle tick");

    // 有根：建树一次
    let root = ManagedSessionRoot {
        session_id: "s1".into(),
        root_pid: 1,
        ..ManagedSessionRoot::default()
    };
    let snapshot = |_: &[ManagedSessionRoot]| {
        snapshots.set(snapshots.get() + 1);
        Vec::new()
    };
    sample_tree_step(&mut machine, std::slice::from_ref(&root), t0, snapshot);
    assert_eq!(snapshots.get(), 1);
    assert_eq!(machine.stats.tree_samples, 1);

    // episode 开着、会话随后全部消失：空根仍喂一次空样本封账，但不建树。
    let mut t = t0 + Duration::from_secs(5);
    machine.on_tree(&[sample("s1", 400.0, 1)], t);
    t += Duration::from_secs(5);
    machine.on_tree(&[sample("s1", 400.0, 1)], t);
    assert_eq!(machine.stats.open_episodes, 1);
    let snapshot = |_: &[ManagedSessionRoot]| {
        snapshots.set(snapshots.get() + 1);
        Vec::new()
    };
    let (_, events) = sample_tree_step(&mut machine, &[], t + Duration::from_secs(2), snapshot);
    assert_eq!(snapshots.get(), 1, "still no snapshot without roots");
    assert!(matches!(&events[0], EpisodeEvent::Closed(_)));
    assert_eq!(machine.stats.open_episodes, 0);
}

/// WSL 根只有在 `resource_policy.wsl_scope` 为 true 时才标 `wsl_scope`（决定要不要起 wsl.exe）。
#[test]
fn session_roots_mark_wsl_scope_only_when_policy_says_scope_exists() {
    use cc_panes_core::models::{PolicyOutcome, ResourcePolicyStatus, SessionResourcePolicy};
    use cc_panes_core::services::terminal_service::SessionStatus;
    let status =
        |id: &str, runtime: &str, policy: Option<ResourcePolicyStatus>| SessionStatusInfo {
            session_id: id.to_string(),
            status: SessionStatus::Active,
            status_source: None,
            last_output_at: 0,
            pid: Some(7),
            exit_code: None,
            current_tool_name: None,
            current_tool_use_id: None,
            current_tool_summary: None,
            updated_at: 0,
            osc_progress: None,
            resource_policy: policy,
            job_memory_warning: None,
            runtime_kind: Some(runtime.to_string()),
            wsl_distro: (runtime == "wsl").then(|| "Ubuntu".to_string()),
            heavy_queue: None,
        };
    let applied = ResourcePolicyStatus::from_outcome(
        &PolicyOutcome::Applied,
        &SessionResourcePolicy::default(),
    );
    let scoped = ResourcePolicyStatus {
        wsl_scope: true,
        ..applied.clone()
    };
    let roots = session_roots(vec![
        status("scoped", "wsl", Some(scoped)),
        status("job-only", "wsl", Some(applied.clone())),
        status("no-policy", "wsl", None),
        status(
            "local",
            "local",
            Some(ResourcePolicyStatus {
                wsl_scope: true,
                ..applied
            }),
        ),
    ]);
    let by_id = |id: &str| roots.iter().find(|r| r.session_id == id).unwrap();
    assert!(by_id("scoped").wsl_scope);
    assert!(
        !by_id("job-only").wsl_scope,
        "Applied on the wsl.exe Job is not a scope"
    );
    assert!(!by_id("no-policy").wsl_scope);
    assert!(!by_id("local").wsl_scope, "never for non-WSL roots");
}

#[test]
fn session_sample_picks_heaviest_process_by_cpu() {
    use cc_panes_core::models::SessionProcessInfo;
    let usage = SessionResourceUsage {
        session_id: "s".into(),
        root_pid: 1,
        cpu_percent: 150.0,
        memory_bytes: 10,
        process_count: 2,
        processes: vec![
            SessionProcessInfo {
                pid: 2,
                parent_pid: Some(1),
                name: "pwsh".into(),
                command: "pwsh".into(),
                cpu_percent: 1.0,
                memory_bytes: 5,
            },
            SessionProcessInfo {
                pid: 3,
                parent_pid: Some(2),
                name: "rustc".into(),
                command: "rustc --crate-name x".into(),
                cpu_percent: 149.0,
                memory_bytes: 5,
            },
        ],
        truncated: None,
        source: None,
    };
    let sample = session_sample(&usage);
    assert_eq!(
        sample.heaviest_command.as_deref(),
        Some("rustc --crate-name x")
    );
    assert_eq!(sample.cpu_percent, 150.0);
}

#[test]
fn usage_payload_serializes_camel_case_for_frontend() {
    let json = serde_json::to_value(HeavySessionUsagePayload {
        session_id: "s".into(),
        cpu_percent: 1.5,
        memory_bytes: 2,
        active: true,
    })
    .unwrap();
    assert_eq!(json["sessionId"], "s");
    assert_eq!(json["cpuPercent"], 1.5);
    assert_eq!(json["memoryBytes"], 2);
    assert_eq!(json["active"], true);
}

#[test]
fn job_memory_recovery_uses_80_percent_hysteresis_and_ignores_unwarned_sessions() {
    let warning = JobMemoryWarning {
        bytes: 1_200,
        limit_bytes: 1_000,
        at: 1,
    };
    let warnings: HashMap<String, JobMemoryWarning> =
        [("hot".to_string(), warning), ("cool".to_string(), warning)]
            .into_iter()
            .collect();
    let usage = |id: &str, mem: u64| SessionResourceUsage {
        session_id: id.to_string(),
        root_pid: 1,
        cpu_percent: 0.0,
        memory_bytes: mem,
        process_count: 1,
        processes: Vec::new(),
        truncated: None,
        source: None,
    };
    let sessions = [usage("hot", 900), usage("cool", 100), usage("unwarned", 0)];
    assert_eq!(
        recovered_job_memory_sessions(&warnings, &sessions),
        vec!["cool".to_string()]
    );
    assert!(recovered_job_memory_sessions(&HashMap::new(), &sessions).is_empty());
}
