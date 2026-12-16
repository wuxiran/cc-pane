use super::*;
use std::sync::atomic::AtomicUsize;
use std::sync::Arc;

const SAMPLE: &str = "unit=ccpanes-1a2b3c4d.scope\nmem=\n2147483648\ncpu=\nusage_usec 5000000\nuser_usec 4000000\nsystem_usec 1000000\nnr_periods 0\nend=\nunit=ccpanes-deadbeef.scope\nmem=\n1024\ncpu=\nend=\nunit=other.scope\nmem=\n9\nend=\n";

#[test]
fn unit_name_takes_first_8_alnum_and_never_empties() {
    assert_eq!(
        wsl_scope_unit_name("1a2b3c4d-ffff-0000"),
        "ccpanes-1a2b3c4d"
    );
    assert_eq!(wsl_scope_unit_name("a-b-c"), "ccpanes-abc");
    assert_eq!(wsl_scope_unit_name("///"), "ccpanes-session");
    assert_eq!(wsl_scope_unit_file("1a2b3c4d"), "ccpanes-1a2b3c4d.scope");
}

#[test]
fn batch_script_has_no_command_substitution() {
    assert!(!WSL_CGROUP_BATCH_SCRIPT.contains("$("));
    assert!(WSL_CGROUP_BATCH_SCRIPT.contains("ccpanes-*.scope"));
}

#[test]
fn parses_batch_output_by_unit_and_ignores_foreign_scopes() {
    let readings = parse_cgroup_batch(SAMPLE);
    assert_eq!(
        readings,
        vec![
            CgroupReading {
                unit: "ccpanes-1a2b3c4d.scope".into(),
                memory_bytes: 2_147_483_648,
                usage_usec: 5_000_000,
            },
            CgroupReading {
                unit: "ccpanes-deadbeef.scope".into(),
                memory_bytes: 1024,
                usage_usec: 0,
            },
        ]
    );
    assert!(parse_cgroup_batch("").is_empty());
    assert!(parse_cgroup_batch("garbage\nmem=\n12\n").is_empty());
}

fn sampler(outputs: Vec<&'static str>, vm: bool) -> (WslCgroupSampler, Arc<AtomicUsize>) {
    let calls = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&calls);
    let sampler = WslCgroupSampler::with_runner(
        Box::new(move |_distro| {
            let index = counter.fetch_add(1, Ordering::SeqCst);
            outputs.get(index).map(|s| s.to_string())
        }),
        Box::new(move || vm),
    );
    (sampler, calls)
}

#[test]
fn zero_wsl_spawns_when_vm_is_not_running() {
    let (sampler, calls) = sampler(vec![SAMPLE], false);
    let usage = sampler.sample(&["Ubuntu".to_string()]);
    assert!(usage.is_empty());
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert_eq!(sampler.spawn_count(), 0);
    // 没有 WSL 根时也不碰 wsl.exe（连 VM 探测都不做）。
    let (sampler, calls) = sampler_vm_panics();
    assert!(sampler.sample(&[]).is_empty());
    assert_eq!(calls.load(Ordering::SeqCst), 0);
}

fn sampler_vm_panics() -> (WslCgroupSampler, Arc<AtomicUsize>) {
    let calls = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&calls);
    let sampler = WslCgroupSampler::with_runner(
        Box::new(move |_| {
            counter.fetch_add(1, Ordering::SeqCst);
            None
        }),
        Box::new(|| panic!("vm gate must not be consulted without WSL roots")),
    );
    (sampler, calls)
}

#[test]
fn one_spawn_per_distro_with_2s_cache_and_cpu_delta() {
    let second = "unit=ccpanes-1a2b3c4d.scope\nmem=\n3000\ncpu=\nusage_usec 6000000\nend=\n";
    let (sampler, calls) = sampler(vec![SAMPLE, second], true);
    let t0 = Instant::now();
    let first = sampler.sample_at(&["Ubuntu".to_string()], t0);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let hot = first["ccpanes-1a2b3c4d.scope"];
    assert_eq!(hot.memory_bytes, 2_147_483_648);
    assert_eq!(hot.cpu_percent, 0.0, "first sample has no delta");

    // 1 s 内：缓存命中，不再起进程
    let cached = sampler.sample_at(&["Ubuntu".to_string()], t0 + Duration::from_secs(1));
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(cached["ccpanes-1a2b3c4d.scope"].memory_bytes, 2_147_483_648);

    // 2 s 后重新读：usage_usec 5s → 6s，经过 2 s → 50% CPU
    let t2 = t0 + Duration::from_secs(2);
    let fresh = sampler.sample_at(&["Ubuntu".to_string()], t2);
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    let hot = fresh["ccpanes-1a2b3c4d.scope"];
    assert_eq!(hot.memory_bytes, 3000);
    assert!((hot.cpu_percent - 50.0).abs() < 0.5, "{}", hot.cpu_percent);
    assert_eq!(sampler.spawn_count(), 2);
}

#[test]
fn runner_failure_yields_empty_but_still_counts_spawn() {
    let (sampler, _) = sampler(vec![], true);
    assert!(sampler.sample(&["Ubuntu".to_string()]).is_empty());
    assert_eq!(sampler.spawn_count(), 1);
}
