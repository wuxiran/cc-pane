use super::*;
use std::time::Duration;

#[test]
fn xpc_ownership_requires_both_exact_app_and_known_coalition() {
    assert!(owned_webkit(1, Some(10), Some(1), Some(10)));
    assert!(!owned_webkit(1, Some(10), Some(2), Some(10)));
    assert!(!owned_webkit(1, Some(10), Some(1), Some(11)));
    assert!(!owned_webkit(1, None, Some(1), None));
    assert!(!owned_webkit(1, Some(10), None, Some(10)));
}

#[test]
fn webkit_roles_use_service_names_and_support_development_variants() {
    assert_eq!(webkit_role("com.apple.WebKit.WebContent"), Some("renderer"));
    assert_eq!(
        webkit_role("com.apple.WebKit.WebContent.Development"),
        Some("renderer")
    );
    assert_eq!(webkit_role("com.apple.WebKit.GPU"), Some("gpu"));
    assert_eq!(webkit_role("com.apple.WebKit.Networking"), Some("network"));
    assert_eq!(webkit_role("com.apple.WebKit.GPUFake"), None);
    assert_eq!(webkit_role("other-webkit"), None);
}

#[test]
fn cpu_baseline_rejects_reused_pids_resets_and_missing_samples() {
    let previous = CpuSample {
        identity: Identity {
            seconds: 1,
            micros: 1,
        },
        total_ticks: 100,
        at: Instant::now(),
    };
    let current = CpuSample {
        total_ticks: 1_000_000_100,
        at: previous.at + Duration::from_secs(1),
        ..previous
    };
    assert_eq!(
        cpu_percent(Some(&previous), current, Some((1, 1))),
        Some(100.0)
    );
    assert_eq!(cpu_percent(None, current, Some((1, 1))), None);
    assert_eq!(
        cpu_percent(
            Some(&previous),
            CpuSample {
                identity: Identity {
                    seconds: 1,
                    micros: 2
                },
                ..current
            },
            Some((1, 1)),
        ),
        None
    );
    assert_eq!(cpu_percent(Some(&current), previous, Some((1, 1))), None);
    assert_eq!(
        cpu_percent(
            Some(&previous),
            CpuSample {
                total_ticks: 1,
                ..current
            },
            Some((1, 1)),
        ),
        None
    );
    assert_eq!(cpu_percent(Some(&previous), previous, Some((1, 1))), None);
}

#[test]
fn native_samples_use_null_for_first_cpu_and_prune_stale_baselines() {
    let topology = super::super::capture_topology().unwrap();
    let mut sampler = DiagnosticSampler::default();
    let first = sampler.sample(&topology, std::process::id(), None);
    let app = first.iter().find(|p| p.role == "app").unwrap();
    assert!(app.resident_bytes > 0);
    assert_eq!(app.cpu_percent, None);
    assert!(serde_json::to_value(app).unwrap()["cpuPercent"].is_null());
    assert_eq!(sampler.previous.len(), first.len());
    assert!(sampler.sample(&topology, u32::MAX, None).is_empty());
    assert!(sampler.previous.is_empty());
}

#[test]
fn cpu_converts_mach_tick_deltas_and_rejects_unavailable_timebase() {
    let previous = CpuSample {
        identity: Identity {
            seconds: 1,
            micros: 2,
        },
        total_ticks: u64::MAX - 24_000_000,
        at: Instant::now(),
    };
    let current = CpuSample {
        total_ticks: u64::MAX,
        at: previous.at + Duration::from_secs(1),
        ..previous
    };
    // Apple Silicon: 24 million Mach ticks represent one CPU second.
    assert_eq!(
        cpu_percent(Some(&previous), current, Some((125, 3))),
        Some(100.0)
    );
    assert_eq!(cpu_percent(Some(&previous), current, None), None);
    assert_eq!(cpu_percent(Some(&previous), current, Some((125, 0))), None);
    assert_eq!(cpu_percent(Some(&previous), current, Some((0, 3))), None);
}

#[test]
#[ignore = "manual busy-loop CPU probe; timing-dependent lower bound is unsuitable for loaded CI"]
fn probe_busy_process_cpu_units() {
    struct Child(std::process::Child);
    impl Drop for Child {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let child = Child(
        std::process::Command::new("/bin/sh")
            .args(["-c", "while :; do :; done"])
            .spawn()
            .unwrap(),
    );
    std::thread::sleep(Duration::from_millis(100));
    let mut sampler = DiagnosticSampler::default();
    let topology = super::super::capture_topology().unwrap();
    sampler.sample(&topology, child.0.id(), None);
    std::thread::sleep(Duration::from_millis(600));
    let sample = sampler.sample(
        &super::super::capture_topology().unwrap(),
        child.0.id(),
        None,
    );
    let process = sample.iter().find(|p| p.pid == child.0.id()).unwrap();
    let cpu = process.cpu_percent.unwrap();
    println!(
        "timebase={:?} single_busy_thread_cpu_percent={cpu}",
        mach_timebase()
    );
    assert!((25.0..=150.0).contains(&cpu), "one busy thread cpu={cpu}");
}

#[test]
#[ignore = "manual metadata-only probe: set CCPANES_DIAGNOSTIC_APP_PID to a running app PID"]
fn probe_running_app_webkit() {
    let app: u32 = std::env::var("CCPANES_DIAGNOSTIC_APP_PID")
        .unwrap()
        .parse()
        .unwrap();
    let topology = super::super::capture_topology().unwrap();
    let mut sampler = DiagnosticSampler::default();
    let started = Instant::now();
    let first = sampler.sample(&topology, app, None);
    println!(
        "first_sample_us={} processes={}",
        started.elapsed().as_micros(),
        serde_json::to_string(&first).unwrap()
    );
    std::thread::sleep(Duration::from_millis(250));
    let started = Instant::now();
    let second = sampler.sample(&super::super::capture_topology().unwrap(), app, None);
    println!(
        "topology_and_second_sample_us={} processes={}",
        started.elapsed().as_micros(),
        serde_json::to_string(&second).unwrap()
    );
    assert!(second.iter().any(|p| p.role == "renderer"));
    assert!(second.iter().any(|p| p.role == "gpu"));
    for process in second.iter().filter(|p| p.role != "app") {
        assert_eq!(responsible_pid(process.pid), Some(app));
        assert_eq!(resource_coalition(process.pid), resource_coalition(app));
    }
}
