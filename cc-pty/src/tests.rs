use super::env_remove_keys;
#[cfg(windows)]
use super::{spawn_pty, PtyConfig};
#[cfg(windows)]
use std::collections::HashMap;

/// 端到端护栏：策略从 `PtyConfig` 一路走到**真实进程的优先级**。
///
/// 单测 job.rs 只证明 Job 的 LimitFlags 被设上了；这里验证经由 spawn_pty
/// 起的真进程确实跑在 BELOW_NORMAL——中间任何一段接线断掉都会被这条测出来。
#[cfg(windows)]
#[test]
fn spawn_pty_applies_below_normal_priority_to_child() {
    use windows::Win32::System::Threading::{
        GetPriorityClass, OpenProcess, BELOW_NORMAL_PRIORITY_CLASS, NORMAL_PRIORITY_CLASS,
        PROCESS_QUERY_LIMITED_INFORMATION,
    };

    let cwd = std::env::temp_dir();
    let spawn = spawn_pty(PtyConfig {
        cols: 80,
        rows: 24,
        cwd,
        command: "cmd.exe".to_string(),
        args: vec!["/C".to_string(), "ping -n 20 127.0.0.1 > nul".to_string()],
        env: HashMap::new(),
        env_remove: Vec::new(),
        resource_policy: crate::resource_policy::SessionResourcePolicy::default(),
        on_job_memory_notify: None,
    })
    .expect("spawn pty");

    let pid = spawn.process.pid();
    assert_ne!(pid, 0, "need a real pid to query priority");

    let priority = unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid)
            .expect("OpenProcess for priority query");
        let class = GetPriorityClass(handle);
        let _ = windows::Win32::Foundation::CloseHandle(handle);
        class
    };

    let _ = spawn.process.kill();
    assert_eq!(
        priority, BELOW_NORMAL_PRIORITY_CLASS.0,
        "expected BELOW_NORMAL ({}), got {priority} (NORMAL is {})",
        BELOW_NORMAL_PRIORITY_CLASS.0, NORMAL_PRIORITY_CLASS.0
    );
}

#[test]
fn env_remove_keys_adds_no_color_once() {
    let keys = env_remove_keys(vec!["TERM".to_string()]);
    assert!(keys.iter().any(|key| key == "TERM"));
    assert_eq!(
        keys.iter().filter(|key| key.as_str() == "NO_COLOR").count(),
        1
    );
    assert_eq!(
        keys.iter()
            .filter(|key| key.as_str() == "NODE_DISABLE_COLORS")
            .count(),
        1
    );
}

#[test]
fn env_remove_keys_does_not_duplicate_no_color() {
    let keys = env_remove_keys(vec!["NO_COLOR".to_string(), "TERM".to_string()]);
    assert_eq!(
        keys.iter().filter(|key| key.as_str() == "NO_COLOR").count(),
        1
    );
    assert_eq!(
        keys.iter()
            .filter(|key| key.as_str() == "NODE_DISABLE_COLORS")
            .count(),
        1
    );
}

#[cfg(unix)]
#[test]
fn unix_nice_target_adds_the_increment_to_the_inherited_value() {
    assert_eq!(super::unix_nice_target(0, 5), 5);
    assert_eq!(super::unix_nice_target(10, 5), 15);
    assert_eq!(super::unix_nice_target(18, 5), 19);
    assert_eq!(super::unix_nice_target(-5, 5), 0);
}
