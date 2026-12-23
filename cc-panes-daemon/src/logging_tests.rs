use super::*;
#[test]
fn rotation_bounds_files_and_preserves_recent_records() {
    let dir = std::env::temp_dir().join(format!(
        "cc-panes-logs-{}-{}",
        std::process::id(),
        crate::server::generate_token()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let mut log = RollingLog::open(dir.join("daemon.log"), 20).unwrap();
    for i in 0..25 {
        log.write(format!("event-{i:02}\n").as_bytes()).unwrap();
    }
    drop(log);
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), RETAINED_FILES);
    assert!(std::fs::read_to_string(dir.join("daemon.log"))
        .unwrap()
        .contains("event-24"));
    for entry in std::fs::read_dir(&dir).unwrap() {
        assert!(entry.unwrap().metadata().unwrap().len() <= 20);
    }
    std::fs::remove_dir_all(dir).unwrap();
}

/// 用默认过滤器装一个只在本线程生效的 subscriber，按给定 target 各打一条日志，
/// 返回实际写出来的内容。
fn render_with_default_filter() -> String {
    use std::sync::{Arc as TestArc, Mutex as TestMutex};

    #[derive(Clone, Default)]
    struct Capture(TestArc<TestMutex<Vec<u8>>>);
    impl std::io::Write for Capture {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    let capture = Capture::default();
    let writer = capture.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::new(DEFAULT_LOG_FILTER))
        .with_ansi(false)
        .with_writer(move || writer.clone())
        .finish();
    tracing::subscriber::with_default(subscriber, || {
        tracing::info!(target: "cc_pty::thread", "pty-info-visible");
        tracing::error!(target: "cc_session_host::output_observer", "host-error-visible");
        tracing::info!(target: "cc_session_host::output_reader", "host-info-visible");
        tracing::info!(target: "cc_panes_core::services", "core-info-visible");
        tracing::debug!(target: "cc_pty::thread", "pty-debug-hidden");
        tracing::info!(target: "some_other_crate", "other-info-hidden");
    });
    let bytes = capture.0.lock().unwrap().clone();
    String::from_utf8(bytes).unwrap()
}

/// M3：终端宿主拆成独立 crate 后，`RUST_LOG` 未设置时它们的诊断也得进日志。
#[test]
fn default_log_filter_covers_terminal_host_crates() {
    let output = render_with_default_filter();
    for visible in [
        "pty-info-visible",
        "host-error-visible",
        "host-info-visible",
        "core-info-visible",
    ] {
        assert!(
            output.contains(visible),
            "{visible} missing from:\n{output}"
        );
    }
    for hidden in ["pty-debug-hidden", "other-info-hidden"] {
        assert!(!output.contains(hidden), "{hidden} leaked into:\n{output}");
    }
}
