use anyhow::{bail, Result};
use ssh2::{Error, ErrorCode, Session};
use std::time::{Duration, Instant};

const AGAIN: ErrorCode = ErrorCode::Session(-37);

pub(super) fn handshake(session: &mut Session, timeout: Duration) -> Result<()> {
    session.set_blocking(false);
    let result = retry(|| session.handshake(), timeout);
    // Failed handshakes must also remain nonblocking during libssh2 cleanup.
    if result.is_ok() {
        session.set_blocking(true);
    }
    result
}

fn retry(mut attempt: impl FnMut() -> Result<(), Error>, timeout: Duration) -> Result<()> {
    let deadline = Instant::now() + timeout;
    loop {
        match attempt() {
            Ok(()) => return Ok(()),
            Err(error) if error.code() == AGAIN => {
                if Instant::now() >= deadline {
                    bail!("SSH handshake timed out");
                }
                std::thread::sleep(Duration::from_millis(1));
            }
            Err(error) => return Err(error.into()),
        }
    }
}

#[cfg(test)]
#[path = "ssh_handshake_tests.rs"]
mod tests;
