use super::*;

#[test]
fn defaults_match_plan() {
    let d = PerformanceSettings::default();
    assert!(d.build_parallelism_enabled);
    assert_eq!(d.build_jobs, None);
    assert_eq!(d.rg_threads, None);
    assert!(d.codex_lightweight_enabled);
    assert!(!d.codex_low_spec_mode);
    assert!(!d.heavy_gate_enabled);
    assert_eq!(d.heavy_gate_slots, None);
    assert_eq!(d.heavy_gate_timeout_secs, 300);
    assert!(d.heavy_ledger_enabled);
    assert!(d.wsl_quota_enabled);
    assert_eq!(d.wsl_cpu_weight, 20);
    assert_eq!(
        d.wsl_memory_high_percent, 0,
        "0 = 不设 MemoryHigh，与 0.12.21 一致"
    );
    assert_eq!(d.job_memory_notify_percent, 25);
    assert_eq!(d.parked_terminal_limit, 6);
    assert_eq!(d.park_delay_secs, 30);
}

#[test]
fn missing_section_and_partial_section_fall_back_to_defaults() {
    let missing: PerformanceSettings = toml::from_str("").expect("empty parses");
    assert_eq!(missing, PerformanceSettings::default());

    let partial: PerformanceSettings =
        toml::from_str("buildJobs = 12\nheavyGateEnabled = true\n").expect("partial parses");
    assert_eq!(partial.build_jobs, Some(12));
    assert!(partial.heavy_gate_enabled);
    assert_eq!(partial.parked_terminal_limit, DEFAULT_PARKED_TERMINAL_LIMIT);
    assert!(partial.codex_lightweight_enabled);
}

#[test]
fn merge_missing_defaults_clamps_every_numeric_field() {
    let mut s = PerformanceSettings {
        build_jobs: Some(0),
        rg_threads: Some(100_000),
        heavy_gate_slots: Some(999),
        heavy_gate_timeout_secs: 1,
        wsl_cpu_weight: 0,
        wsl_memory_high_percent: 250,
        job_memory_notify_percent: 101,
        parked_terminal_limit: 0,
        park_delay_secs: 10_000,
        ..PerformanceSettings::default()
    };
    s.merge_missing_defaults();
    assert_eq!(s.build_jobs, None, "explicit 0 means auto");
    assert_eq!(s.rg_threads, Some(MAX_BUILD_JOBS));
    assert_eq!(s.heavy_gate_slots, Some(MAX_HEAVY_GATE_SLOTS));
    assert_eq!(s.heavy_gate_timeout_secs, MIN_HEAVY_GATE_TIMEOUT_SECS);
    assert_eq!(s.wsl_cpu_weight, MIN_WSL_CPU_WEIGHT);
    assert_eq!(s.wsl_memory_high_percent, MAX_WSL_MEMORY_HIGH_PERCENT);
    assert_eq!(s.job_memory_notify_percent, MAX_JOB_MEMORY_NOTIFY_PERCENT);
    assert_eq!(s.parked_terminal_limit, MIN_PARKED_TERMINAL_LIMIT);
    assert_eq!(s.park_delay_secs, MAX_PARK_DELAY_SECS);

    let mut upper = PerformanceSettings {
        heavy_gate_timeout_secs: 999_999,
        wsl_cpu_weight: 999_999,
        parked_terminal_limit: 99,
        park_delay_secs: 1,
        ..PerformanceSettings::default()
    };
    upper.merge_missing_defaults();
    assert_eq!(upper.heavy_gate_timeout_secs, MAX_HEAVY_GATE_TIMEOUT_SECS);
    assert_eq!(upper.wsl_cpu_weight, MAX_WSL_CPU_WEIGHT);
    assert_eq!(upper.parked_terminal_limit, MAX_PARKED_TERMINAL_LIMIT);
    assert_eq!(upper.park_delay_secs, MIN_PARK_DELAY_SECS);
}

#[test]
fn merge_missing_defaults_is_identity_on_defaults_and_zero_percent_means_off() {
    let mut s = PerformanceSettings {
        wsl_memory_high_percent: 0,
        job_memory_notify_percent: 0,
        ..PerformanceSettings::default()
    };
    let before = s.clone();
    s.merge_missing_defaults();
    assert_eq!(s, before);
}

#[test]
fn effective_build_jobs_reserves_cores_with_floor() {
    let auto = PerformanceSettings::default();
    assert_eq!(auto.effective_build_jobs(32), 24);
    assert_eq!(auto.effective_build_jobs(16), 8);
    assert_eq!(auto.effective_build_jobs(8), 2);
    assert_eq!(auto.effective_build_jobs(4), 2);
    assert_eq!(auto.effective_build_jobs(1), 2);

    let explicit = PerformanceSettings {
        build_jobs: Some(6),
        ..PerformanceSettings::default()
    };
    assert_eq!(explicit.effective_build_jobs(32), 6);
}

#[test]
fn effective_rg_threads_halves_build_jobs_with_floor() {
    let auto = PerformanceSettings::default();
    assert_eq!(auto.effective_rg_threads(32), 12);
    assert_eq!(auto.effective_rg_threads(8), 2);

    let explicit = PerformanceSettings {
        rg_threads: Some(3),
        ..PerformanceSettings::default()
    };
    assert_eq!(explicit.effective_rg_threads(32), 3);

    let derived = PerformanceSettings {
        build_jobs: Some(10),
        ..PerformanceSettings::default()
    };
    assert_eq!(derived.effective_rg_threads(32), 5);
}

#[test]
fn effective_heavy_slots_scales_by_eight_cores_and_clamps() {
    let auto = PerformanceSettings::default();
    assert_eq!(auto.effective_heavy_slots(32), 4);
    assert_eq!(auto.effective_heavy_slots(4), 1);
    assert_eq!(auto.effective_heavy_slots(1024), 32);

    let explicit = PerformanceSettings {
        heavy_gate_slots: Some(2),
        ..PerformanceSettings::default()
    };
    assert_eq!(explicit.effective_heavy_slots(64), 2);
}
