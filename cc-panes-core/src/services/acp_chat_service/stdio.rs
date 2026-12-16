//! Adapter stdout (ndjson records) and stderr readers.
use super::*;
use message_router::route_message;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{ChildStderr, ChildStdout};

pub(super) async fn read_stdout(session: Arc<AcpChatSession>, stdout: ChildStdout) {
    let mut reader = BufReader::new(stdout);
    let mut record = Vec::new();
    loop {
        record.clear();
        match reader.read_until(b'\n', &mut record).await {
            Ok(0) => break,
            Ok(_) => {
                let trimmed = trim_record_ending(&record);
                if trimmed.is_empty() {
                    continue;
                }
                match serde_json::from_slice::<Value>(trimmed) {
                    Ok(message) => route_message(&session, message).await,
                    Err(error) => {
                        // Adapters occasionally write banners to stdout.
                        // Surface it without logging the raw payload.
                        session.emit("protocol_noise", json!({"error": error.to_string()}));
                    }
                }
            }
            Err(error) => {
                finish_after_stdout_closed(
                    session,
                    Some(format!("Failed to read ACP output: {error}")),
                )
                .await;
                return;
            }
        }
    }
    finish_after_stdout_closed(session, None).await;
}

pub(super) async fn read_stderr(session: Arc<AcpChatSession>, stderr: ChildStderr) {
    let mut reader = BufReader::new(stderr);
    let mut record = Vec::new();
    loop {
        record.clear();
        match reader.read_until(b'\n', &mut record).await {
            Ok(0) => return,
            Ok(_) => {
                let line = String::from_utf8_lossy(trim_record_ending(&record))
                    .trim()
                    .to_string();
                if !line.is_empty() {
                    session.push_stderr_line(line).await;
                }
            }
            Err(error) => {
                debug!(error = %error, "ACP stderr reader stopped");
                return;
            }
        }
    }
}

pub(super) fn trim_record_ending(record: &[u8]) -> &[u8] {
    let record = record.strip_suffix(b"\n").unwrap_or(record);
    record.strip_suffix(b"\r").unwrap_or(record)
}
