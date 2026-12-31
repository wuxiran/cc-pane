use super::*;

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
