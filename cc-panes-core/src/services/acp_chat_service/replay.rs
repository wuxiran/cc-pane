//! A load response is a transaction boundary for the agent's streamed history.
//! Failed, timed out or cancelled loads must discard provisional replay content.
use crate::utils::AppResult;
use std::future::Future;

struct ReplayBoundary<F: Fn(&str)> {
    emit: F,
    committed: bool,
}

impl<F: Fn(&str)> Drop for ReplayBoundary<F> {
    fn drop(&mut self) {
        if !self.committed {
            (self.emit)("abort");
        }
    }
}

pub(super) async fn load<T, F, Fut>(emit: F, request: Fut) -> AppResult<T>
where
    F: Fn(&str),
    Fut: Future<Output = AppResult<T>>,
{
    let mut boundary = ReplayBoundary {
        emit,
        committed: false,
    };
    (boundary.emit)("begin");
    let result = request.await?;
    boundary.committed = true;
    (boundary.emit)("commit");
    Ok(result)
}

#[cfg(test)]
#[path = "replay_tests.rs"]
mod tests;
