//! A Pi launcher can be a shim whose descendants inherit the RPC pipes.
//! Attach before executing the shim, then observe its exit independently of EOF.
use std::future::Future;

use tokio::process::{Child, Command};
use tokio::sync::watch;
use windows::core::Owned;
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Thread32First, Thread32Next, TH32CS_SNAPTHREAD, THREADENTRY32,
};
use windows::Win32::System::Threading::{
    GetProcessIdOfThread, OpenThread, ResumeThread, CREATE_NO_WINDOW, CREATE_SUSPENDED,
    THREAD_QUERY_LIMITED_INFORMATION, THREAD_SUSPEND_RESUME,
};

use crate::services::process_guard::ProcessGuard;
use crate::utils::{AppError, AppResult};

pub(super) fn configure(command: &mut Command) {
    command.creation_flags((CREATE_NO_WINDOW | CREATE_SUSPENDED).0);
}

pub(super) fn attach(child: &Child) -> AppResult<ProcessGuard> {
    let raw = child.raw_handle().ok_or("Missing Pi RPC process handle")?;
    let guard = ProcessGuard::attach_raw_handle(raw)?;
    resume(child.id().ok_or("Missing Pi RPC process id")?)?;
    Ok(guard)
}

// Tokio exposes the process handle but not the initial suspended thread.
// Recheck the owning process on the opened handle before resuming it.
fn resume(pid: u32) -> AppResult<()> {
    let win_error = |error: windows::core::Error| AppError::from(error.to_string());
    // SAFETY: Toolhelp and OpenThread return owned handles. Owned closes both
    // on every return path. The thread entry is initialized to the required size.
    unsafe {
        let snapshot =
            Owned::new(CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0).map_err(win_error)?);
        let mut entry = THREADENTRY32 {
            dwSize: std::mem::size_of::<THREADENTRY32>() as u32,
            ..Default::default()
        };
        Thread32First(*snapshot, &mut entry).map_err(win_error)?;
        while entry.th32OwnerProcessID != pid {
            Thread32Next(*snapshot, &mut entry).map_err(win_error)?;
        }
        let thread = Owned::new(
            OpenThread(
                THREAD_QUERY_LIMITED_INFORMATION | THREAD_SUSPEND_RESUME,
                false,
                entry.th32ThreadID,
            )
            .map_err(win_error)?,
        );
        if GetProcessIdOfThread(*thread) != pid || ResumeThread(*thread) != 1 {
            return Err("Could not resume suspended Pi RPC process".into());
        }
    }
    Ok(())
}

type Exit = Result<Option<i32>, String>;

pub(super) struct Process {
    cancel: watch::Sender<bool>,
    exit: watch::Receiver<Option<Exit>>,
}

impl Process {
    /// The unpolled monitor owns the job across the registration await. If
    /// start is cancelled there, dropping the future closes the job immediately.
    pub(super) fn supervise(
        mut child: Child,
        job: ProcessGuard,
    ) -> (Self, impl Future<Output = ()>) {
        let (cancel, mut cancelled) = watch::channel(false);
        let (exited, exit) = watch::channel(None);
        let monitor = async move {
            let status = tokio::select! {
                status = child.wait() => {
                    // Descendants can keep stdout/stderr open after the shim exits.
                    drop(job);
                    status
                }
                _ = cancelled.changed() => {
                    // Explicitly request a clean stop code. KILL_ON_JOB_CLOSE
                    // remains the backstop if termination fails.
                    job.kill_tree();
                    drop(job);
                    child.wait().await
                }
            };
            exited.send_replace(Some(status.map(|s| s.code()).map_err(|e| e.to_string())));
        };
        (Self { cancel, exit }, monitor)
    }

    pub(super) async fn wait(&self) -> Exit {
        let mut exit = self.exit.clone();
        loop {
            if let Some(result) = exit.borrow_and_update().clone() {
                return result;
            }
            if exit.changed().await.is_err() {
                return Err("Pi RPC process monitor stopped unexpectedly".into());
            }
        }
    }

    pub(super) async fn stop(&self) -> Exit {
        self.cancel.send_replace(true);
        self.wait().await
    }
}
