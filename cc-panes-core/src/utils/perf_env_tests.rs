use super::*;

fn settings(enabled: bool) -> PerformanceSettings {
    PerformanceSettings {
        build_parallelism_enabled: enabled,
        ..PerformanceSettings::default()
    }
}

#[test]
fn disabled_plan_is_empty_and_writes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let plan = build_perf_env(&settings(false), 32, dir.path(), PerfEnvRuntime::Local);
    assert!(plan.is_empty());
    assert_eq!(plan.rg_config_path, None);
    assert!(!dir.path().join("runtime").exists());
}

#[test]
fn plan_uses_effective_jobs_and_makeflags_format() {
    let plan = plan_perf_env(&settings(true), 32, None);
    let vars: HashMap<_, _> = plan.vars.iter().cloned().collect();
    assert_eq!(vars["CARGO_BUILD_JOBS"], "24");
    assert_eq!(vars["MAKEFLAGS"], "-j24");
    assert_eq!(vars["CMAKE_BUILD_PARALLEL_LEVEL"], "24");
    assert_eq!(vars["RAYON_NUM_THREADS"], "24");
    assert_eq!(vars["UV_THREADPOOL_SIZE"], "24");
    assert!(!vars.contains_key(RIPGREP_CONFIG_ENV));
}

#[test]
fn local_plan_writes_rg_config_idempotently() {
    let dir = tempfile::tempdir().unwrap();
    let plan = build_perf_env(&settings(true), 32, dir.path(), PerfEnvRuntime::Local);
    let path = plan.rg_config_path.clone().expect("rgrc written");
    assert_eq!(path, dir.path().join("runtime").join("rgrc"));
    let content = std::fs::read_to_string(&path).unwrap();
    assert_eq!(content, "--threads=12\n");
    assert!(
        !content.contains("--max-columns"),
        "rgrc must not change Grep output semantics"
    );
    let first_mtime = std::fs::metadata(&path).unwrap().modified().unwrap();
    let vars: HashMap<_, _> = plan.vars.iter().cloned().collect();
    assert_eq!(vars[RIPGREP_CONFIG_ENV], path.to_string_lossy());

    std::thread::sleep(std::time::Duration::from_millis(20));
    let again = build_perf_env(&settings(true), 32, dir.path(), PerfEnvRuntime::Local);
    assert_eq!(again, plan);
    assert_eq!(
        std::fs::metadata(&path).unwrap().modified().unwrap(),
        first_mtime,
        "unchanged content must not be rewritten"
    );

    let fewer = PerformanceSettings {
        rg_threads: Some(3),
        ..settings(true)
    };
    build_perf_env(&fewer, 32, dir.path(), PerfEnvRuntime::Local);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "--threads=3\n");
}

#[test]
fn ssh_plan_omits_rg_config_path() {
    let dir = tempfile::tempdir().unwrap();
    let plan = build_perf_env(&settings(true), 32, dir.path(), PerfEnvRuntime::Ssh);
    assert_eq!(plan.vars.len(), PERF_ENV_PORTABLE_KEYS.len());
    assert!(plan.rg_config_path.is_none());
    assert!(!dir.path().join("runtime").join("rgrc").exists());
}

#[test]
fn apply_never_overrides_existing_or_inherited_keys() {
    let plan = plan_perf_env(
        &settings(true),
        32,
        Some(PathBuf::from("C:/d/runtime/rgrc")),
    );
    let mut env = HashMap::new();
    env.insert("MAKEFLAGS".to_string(), "-j2".to_string());
    let applied = apply_perf_env_with(&mut env, &plan, |key| key == "CARGO_BUILD_JOBS");

    assert_eq!(env["MAKEFLAGS"], "-j2", "profile/provider value wins");
    assert!(
        !env.contains_key("CARGO_BUILD_JOBS"),
        "inherited process env wins"
    );
    assert_eq!(env["RAYON_NUM_THREADS"], "24");
    assert_eq!(
        applied,
        vec![
            "CMAKE_BUILD_PARALLEL_LEVEL",
            "RAYON_NUM_THREADS",
            "UV_THREADPOOL_SIZE",
            RIPGREP_CONFIG_ENV
        ]
    );
}

#[test]
fn wslenv_entries_mark_only_the_path_key() {
    let entries = wslenv_entries(&[
        "CARGO_BUILD_JOBS".to_string(),
        RIPGREP_CONFIG_ENV.to_string(),
    ]);
    assert_eq!(entries, vec!["CARGO_BUILD_JOBS", "RIPGREP_CONFIG_PATH/p"]);
}

#[test]
fn remote_exports_only_portable_keys_and_keep_remote_values() {
    let plan = plan_perf_env(&settings(true), 16, Some(PathBuf::from("C:/x/rgrc")));
    let mut env = HashMap::new();
    apply_perf_env_with(&mut env, &plan, |_| false);
    let statements = remote_export_statements(&env, |v| format!("'{v}'"));
    assert_eq!(statements.len(), 5);
    assert!(statements.contains(&"export MAKEFLAGS=${MAKEFLAGS:-'-j8'}".to_string()));
    assert!(statements.contains(&"export CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS:-'8'}".to_string()));
    assert!(!statements.iter().any(|s| s.contains(RIPGREP_CONFIG_ENV)));
}
