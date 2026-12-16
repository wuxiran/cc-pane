//! File scans and large copies must neither block the UI/Tokio workers nor
//! create an unbounded burst of disk work when several windows refresh.
use crate::utils::{AppError, AppResult};
use tokio::sync::Semaphore;

static IO_JOBS: Semaphore = Semaphore::const_new(4);

/// Async I/O uses the same admission limit without occupying a blocking thread.
pub(super) async fn run_async<T>(
    task: impl std::future::Future<Output = AppResult<T>>,
) -> AppResult<T> {
    let _permit = IO_JOBS
        .acquire()
        .await
        .map_err(|e| AppError::from(e.to_string()))?;
    task.await
}

pub(super) async fn run<T: Send + 'static>(
    task: impl FnOnce() -> AppResult<T> + Send + 'static,
) -> AppResult<T> {
    run_with_limit(&IO_JOBS, task).await
}

async fn run_with_limit<T: Send + 'static>(
    limit: &'static Semaphore,
    task: impl FnOnce() -> AppResult<T> + Send + 'static,
) -> AppResult<T> {
    let permit = limit
        .acquire()
        .await
        .map_err(|e| AppError::from(e.to_string()))?;
    tauri::async_runtime::spawn_blocking(move || {
        // Hold the permit until real I/O ends, even if the caller is cancelled.
        let _permit = permit;
        task()
    })
    .await
    .map_err(|e| AppError::from(e.to_string()))?
}

#[cfg(test)]
#[path = "blocking_tests.rs"]
mod tests;
