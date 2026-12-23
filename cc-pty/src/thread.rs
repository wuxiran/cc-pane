//! Named, fallible runtime threads. Never use `thread::spawn` for production work:
//! its allocation/OS failure panics and can take down every terminal in the process.

use std::io;
use std::thread::{Builder, JoinHandle};

pub fn spawn_named<F, T>(name: &str, task: F) -> io::Result<JoinHandle<T>>
where
    F: FnOnce() -> T + Send + 'static,
    T: Send + 'static,
{
    #[cfg(any(test, feature = "test-util"))]
    if FAIL_NEXT.with(|flag| flag.replace(false)) {
        return Err(io::Error::new(
            io::ErrorKind::WouldBlock,
            format!("injected thread creation failure: {name}"),
        ));
    }
    Builder::new().name(name.to_owned()).spawn(task).map_err(|error| {
        tracing::error!(thread_name = name, error = %error, os_error = ?error.raw_os_error(), "failed to create runtime thread");
        error
    })
}

/// Optional background work may be skipped, but its degradation must remain visible.
pub fn spawn_optional(name: &str, task: impl FnOnce() + Send + 'static) {
    if let Err(error) = spawn_named(name, task) {
        tracing::warn!(thread_name = name, %error, "optional background task disabled for this run");
    }
}

#[cfg(any(test, feature = "test-util"))]
thread_local! { static FAIL_NEXT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }

/// 测试用故障注入：让本线程下一次 [`spawn_named`] 返回错误。
#[cfg(any(test, feature = "test-util"))]
pub fn fail_next_spawn() {
    FAIL_NEXT.with(|flag| flag.set(true));
}

#[cfg(test)]
#[path = "thread_tests.rs"]
mod tests;
