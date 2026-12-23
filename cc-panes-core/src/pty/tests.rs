//! `spawn_pty` 的 cwd 闸门测试：校验在 core 这层（`validate_spawn_cwd` 返回带错误码的
//! `AppError`），PTY 本体测试随 `cc-pty` 走。

use super::{spawn_pty, PtyConfig};
use std::collections::HashMap;
use std::path::PathBuf;

fn invalid_cwd_config(cwd: PathBuf) -> PtyConfig {
    PtyConfig {
        cols: 80,
        rows: 24,
        cwd,
        command: String::new(),
        args: Vec::new(),
        env: HashMap::new(),
        env_remove: Vec::new(),
        resource_policy: crate::models::SessionResourcePolicy::default(),
        on_job_memory_notify: None,
    }
}

fn temp_test_path(kind: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "cc-panes-spawn-pty-{kind}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system clock")
            .as_nanos()
    ))
}

#[test]
fn spawn_pty_rejects_missing_cwd_before_portable_pty_fallback() {
    let path = temp_test_path("missing");
    let error = match spawn_pty(invalid_cwd_config(path)) {
        Ok(_) => panic!("missing cwd must fail"),
        Err(error) => error,
    };

    assert!(error.to_string().contains("PATH_NOT_FOUND"));
}

#[test]
fn spawn_pty_rejects_file_cwd_before_portable_pty_fallback() {
    let path = temp_test_path("file");
    std::fs::write(&path, b"not a directory").expect("create test file");

    let error = match spawn_pty(invalid_cwd_config(path.clone())) {
        Ok(_) => panic!("file cwd must fail"),
        Err(error) => error,
    };
    std::fs::remove_file(path).expect("remove test file");

    assert!(error.to_string().contains("PATH_NOT_DIRECTORY"));
}
