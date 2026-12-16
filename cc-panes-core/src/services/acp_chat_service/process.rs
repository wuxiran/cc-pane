//! Own the child in one task, with cancellation independent of its wait future.
//! Both adapter and ACP terminal processes use this lifecycle so closing a chat
//! also terminates descendants and releases their inherited stdout/stderr pipes.

use crate::services::process_guard::ProcessGuard;
use crate::utils::{AppError, AppResult};
use std::process::ExitStatus;
use tokio::process::Child;
use tokio::sync::watch;

type ProcessExit = Result<ExitStatus, String>;

/// Sends cancellation even if a caller drops its pending `kill()` future.
/// Dropping the owner closes the channel, which also stops the child.
pub(crate) struct AcpProcess {
    cancel: watch::Sender<bool>,
    exit: watch::Receiver<Option<ProcessExit>>,
}

struct TreeGuard(Option<ProcessGuard>);

impl TreeGuard {
    fn terminate(&mut self) {
        if let Some(guard) = self.0.take() {
            guard.kill_tree();
        }
    }
}

impl Drop for TreeGuard {
    fn drop(&mut self) {
        self.terminate();
    }
}

impl AcpProcess {
    pub(crate) fn new(mut child: Child, guard: Option<ProcessGuard>) -> Self {
        let (cancel, mut cancelled) = watch::channel(false);
        let (exited, exit) = watch::channel(None);
        let mut guard = TreeGuard(guard);
        tokio::spawn(async move {
            let result = tokio::select! {
                result = child.wait() => result,
                _ = cancelled.changed() => {
                    // `changed` also resolves if the owner is dropped. Do not
                    // hold any caller-visible mutex while awaiting process exit.
                    guard.terminate();
                    let _ = child.start_kill();
                    child.wait().await
                }
            };
            // A successful root process can leave background descendants behind.
            // Kill those before announcing exit, so readers can drain to EOF.
            drop(guard);
            let _ = exited.send(Some(result.map_err(|error| error.to_string())));
        });
        Self { cancel, exit }
    }

    pub(crate) fn request_kill(&self) {
        self.cancel.send_replace(true);
    }

    pub(crate) async fn kill(&self) -> ProcessExit {
        self.request_kill();
        self.wait().await
    }

    pub(crate) async fn wait(&self) -> ProcessExit {
        let mut exit = self.exit.clone();
        loop {
            if let Some(result) = exit.borrow_and_update().clone() {
                return result;
            }
            if exit.changed().await.is_err() {
                return Err("ACP process monitor stopped before reporting exit".to_string());
            }
        }
    }
}

pub(in crate::services) fn attach_guard(child: &Child) -> AppResult<Option<ProcessGuard>> {
    #[cfg(windows)]
    {
        let Some(handle) = child.raw_handle() else {
            return Err(AppError::coded(
                "ACP_GUARD_FAILED",
                "ACP agent process handle was unavailable for the job guard",
            ));
        };
        ProcessGuard::attach_raw_handle(handle).map(Some)
    }
    #[cfg(unix)]
    {
        let Some(pid) = child.id() else {
            return Err(AppError::coded(
                "ACP_GUARD_FAILED",
                "ACP agent pid was unavailable for the process-group guard",
            ));
        };
        ProcessGuard::attach_pid(pid as i32).map(Some)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = child;
        Ok(None)
    }
}

#[cfg(all(test, unix))]
#[path = "process_tests.rs"]
mod tests;
