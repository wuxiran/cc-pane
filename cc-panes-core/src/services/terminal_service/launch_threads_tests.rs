use super::super::test_session_tests::TestSession;
use super::*;
struct Process(std::sync::atomic::AtomicUsize);
impl PtyProcess for Process {
    fn resize(&self, _: u16, _: u16) -> Result<()> {
        Ok(())
    }
    fn pid(&self) -> u32 {
        0
    }
    fn kill(&self) -> Result<()> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
    fn wait(&self) -> Result<std::process::ExitStatus> {
        self.0.fetch_add(10, Ordering::SeqCst);
        #[cfg(unix)]
        use std::os::unix::process::ExitStatusExt;
        #[cfg(windows)]
        use std::os::windows::process::ExitStatusExt;
        Ok(std::process::ExitStatus::from_raw(0))
    }
}

#[test]
fn issue64_failed_thread_rolls_back_only_new_launch_and_reaps_child() {
    let (service, _dir) = super::super::tests::terminal_service_for_test();
    let process = Arc::new(Process(std::sync::atomic::AtomicUsize::new(0)));
    {
        let _guard = LaunchThreadGuard::new(&service, "fixture", process.clone());
        crate::pty::thread::fail_next_spawn();
        assert!(spawn_terminal_writer("fixture".into(), Box::new(std::io::sink())).is_err());
    }
    assert_eq!(process.0.load(Ordering::SeqCst), 11);
    assert!(service.host.lock_sessions().unwrap().is_empty());
}

#[test]
fn issue64_partial_start_failure_releases_channels_and_keeps_other_sessions() {
    for stage in ["batch", "reader", "wait"] {
        let (service, _dir) = super::super::tests::terminal_service_for_test();
        let process = Arc::new(Process(std::sync::atomic::AtomicUsize::new(0)));
        super::super::tests::install_recording_session(
            &service,
            "existing",
            Arc::new(Mutex::new(Vec::new())),
        );
        TestSession::recording(Arc::new(Mutex::new(Vec::new())))
            .process(process.clone())
            .install(&service, "new");
        let (cancelled, flow) = {
            let sessions = service.host.lock_sessions().unwrap();
            let session = &sessions["new"];
            (session.cancelled.clone(), session.output_flow.clone())
        };
        let (tx, rx) = mpsc::channel::<()>();
        let finished = crate::pty::thread::spawn_named("started-sibling", move || {
            assert!(rx.recv_timeout(Duration::from_secs(3)).is_err());
        })
        .unwrap();
        {
            let _guard = LaunchThreadGuard::new(&service, "new", process.clone());
            crate::pty::thread::fail_next_spawn();
            assert!(crate::pty::thread::spawn_named(stage, move || drop(tx)).is_err());
        }
        finished.join().unwrap();
        assert_eq!(process.0.load(Ordering::SeqCst), 11);
        assert!(cancelled.load(Ordering::Acquire));
        // Released gates must not keep an already-started PTY reader parked.
        assert!(matches!(
            flow.park_if_paused(&cancelled),
            ParkOutcome::NotParked
        ));
        assert!(service
            .host
            .lock_sessions()
            .unwrap()
            .contains_key("existing"));
        assert!(!service.host.lock_sessions().unwrap().contains_key("new"));
    }
}

#[cfg(windows)]
#[test]
fn issue64_failed_thread_reaps_only_its_isolated_windows_pty() {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{
        OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE,
    };
    let (service, dir) = super::super::tests::terminal_service_for_test();
    for stage in ["writer", "batch", "reader", "wait"] {
        let spawned = spawn_pty(PtyConfig {
            cols: 80,
            rows: 24,
            cwd: dir.path().to_owned(),
            command: std::env::var("COMSPEC").unwrap_or_else(|_| "cmd.exe".into()),
            args: vec![
                "/D".into(),
                "/Q".into(),
                "/C".into(),
                "set /p issue64_fixture=".into(),
            ],
            env: HashMap::new(),
            env_remove: Vec::new(),
            resource_policy: Default::default(),
            on_job_memory_notify: None,
        })
        .unwrap();
        let handle =
            unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, spawned.process.pid()) }.unwrap();
        {
            let _guard = LaunchThreadGuard::new(&service, "windows-fixture", spawned.process);
            // Ownership ordering mirrors the production launch: pipes close before ConPTY.
            let _reader = spawned.reader;
            let _writer = spawned.writer;
            crate::pty::thread::fail_next_spawn();
            assert!(crate::pty::thread::spawn_named(stage, || {}).is_err());
        }
        let result = unsafe { WaitForSingleObject(handle, 3_000) };
        unsafe { CloseHandle(handle) }.unwrap();
        assert_eq!(
            result.0, 0,
            "failed {stage} launch left its PTY process alive"
        );
    }
}
