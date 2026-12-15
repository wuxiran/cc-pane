//! Run this test binary as a local shim and its child. No Pi, shell or network.
use std::os::windows::io::AsRawHandle;
use std::path::Path;
use std::time::Duration;

use windows::core::Owned;
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows::Win32::System::Threading::{OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE};

pub(super) const MODE: &str = "CCPANES_PI_RPC_TEST_MODE";

pub(super) fn command() -> (String, Vec<String>) {
    let (_, name) = concat!(module_path!(), "::rpc_child")
        .split_once("::")
        .unwrap();
    (
        std::env::current_exe()
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned(),
        vec![
            "--exact".into(),
            name.into(),
            "--ignored".into(),
            "--nocapture".into(),
        ],
    )
}

#[test]
#[ignore = "private subprocess fixture for Pi RPC lifecycle tests"]
fn rpc_child() {
    let Ok(mode) = std::env::var(MODE) else {
        return;
    };
    match mode.as_str() {
        "stdout-before-exit" => {
            // SAFETY: this dedicated fixture owns its redirected pipe. Exit
            // directly below so the test harness never prints to it again.
            unsafe { CloseHandle(HANDLE(std::io::stdout().as_raw_handle())) }.unwrap();
            std::fs::write("closed", b"").unwrap();
        }
        "descendant" => {
            std::fs::write("leaf.pid", std::process::id().to_string()).unwrap();
            std::fs::write("started", b"").unwrap();
        }
        _ => {
            std::fs::write("root.pid", std::process::id().to_string()).unwrap();
            let (exe, args) = command();
            let mut leaf = crate::utils::no_window_command(exe)
                .args(args)
                .env(MODE, "descendant")
                .spawn()
                .unwrap();
            // The leaf deliberately outlives this shim and inherits both pipes.
            if mode == "shim-exit" {
                for _ in 0..1500 {
                    if Path::new("release").exists() {
                        std::process::exit(0);
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
            leaf.wait().unwrap();
            std::process::exit(0);
        }
    }
    std::thread::sleep(Duration::from_secs(15));
    std::process::exit(0);
}

pub(super) struct Tree([Owned<HANDLE>; 2]);

impl Tree {
    pub(super) async fn running(dir: &Path) -> Self {
        super::wait_for_path_state(&dir.join("started"), true).await;
        Self(["root.pid", "leaf.pid"].map(|name| {
            let pid = std::fs::read_to_string(dir.join(name))
                .unwrap()
                .parse()
                .unwrap();
            // SAFETY: hold the original process handles across cancellation so
            // a PID being recycled cannot turn this into a false positive.
            let process =
                unsafe { Owned::new(OpenProcess(PROCESS_SYNCHRONIZE, false, pid).unwrap()) };
            assert_eq!(unsafe { WaitForSingleObject(*process, 0) }, WAIT_TIMEOUT);
            process
        }))
    }

    pub(super) async fn assert_exited(&self) {
        tokio::time::timeout(Duration::from_secs(3), async {
            for process in &self.0 {
                loop {
                    // SAFETY: the process handle remains owned for every poll.
                    match unsafe { WaitForSingleObject(**process, 0) } {
                        WAIT_OBJECT_0 => break,
                        WAIT_TIMEOUT => tokio::time::sleep(Duration::from_millis(10)).await,
                        other => panic!("unexpected process wait status: {other:?}"),
                    }
                }
            }
        })
        .await
        .expect("Pi RPC shim or descendant survived cleanup");
    }
}
