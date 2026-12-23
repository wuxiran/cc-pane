//! 写线程：每个会话一条，串行把字节写进 PTY，并逐笔回执（背压来源）。

use anyhow::{anyhow, Result};
use std::io::Write;
use std::sync::mpsc;
use std::time::Duration;
use tracing::{debug, info, warn};

pub enum WriterCommand {
    Write {
        data: Vec<u8>,
        ack: mpsc::Sender<Result<(), String>>,
    },
}

pub const TERMINAL_WRITE_CHUNK_SIZE: usize = 16 * 1024;

pub const TERMINAL_WRITE_ACK_TIMEOUT: Duration = Duration::from_secs(5);

/// 输入日志只记长度，不记内容（可能是密码 / prompt）。
pub fn summarize_input_bytes(data: &[u8]) -> serde_json::Value {
    serde_json::json!({ "charCount": String::from_utf8_lossy(data).chars().count(), "utf8Bytes": data.len() })
}

pub fn spawn_terminal_writer(
    session_id: String,
    mut writer: Box<dyn Write + Send>,
) -> std::io::Result<mpsc::SyncSender<WriterCommand>> {
    let (writer_tx, writer_rx) = mpsc::sync_channel::<WriterCommand>(64);

    cc_pty::thread::spawn_named("cc-panes-pty-writer", move || {
        let mut logged_first_write = false;
        while let Ok(command) = writer_rx.recv() {
            match command {
                WriterCommand::Write { data, ack } => {
                    // INFO 级首笔写入：「应用里输入无反应」取证的分界点——daemon 收没收
                    // 到 IPC 写入，一条日志即可分辨（debug 级 trace 生产版不可见）。
                    if !logged_first_write {
                        logged_first_write = true;
                        info!(
                            session_id = %session_id,
                            input = %summarize_input_bytes(&data),
                            "terminal-input.info pty.writer.first-write"
                        );
                    }
                    debug!(
                        session_id = %session_id,
                        input = %summarize_input_bytes(&data),
                        "terminal-input.trace pty.writer.write"
                    );
                    let result = writer
                        .write_all(&data)
                        .and_then(|_| writer.flush())
                        .map_err(|error| error.to_string());
                    let should_stop = result.is_err();
                    let _ = ack.send(result);

                    if should_stop {
                        warn!(session_id = %session_id, "Terminal writer stopped after write error");
                        break;
                    }
                }
            }
        }
    })?;

    Ok(writer_tx)
}

pub fn write_via_writer_tx(
    writer_tx: &mpsc::SyncSender<WriterCommand>,
    data: Vec<u8>,
) -> Result<()> {
    if data.is_empty() {
        return Ok(());
    }

    let (ack_tx, ack_rx) = mpsc::channel();
    writer_tx
        .try_send(WriterCommand::Write { data, ack: ack_tx })
        .map_err(|error| match error {
            mpsc::TrySendError::Full(_) => anyhow!("Terminal input queue is full"),
            mpsc::TrySendError::Disconnected(_) => anyhow!("Terminal writer is closed"),
        })?;

    match ack_rx.recv_timeout(TERMINAL_WRITE_ACK_TIMEOUT) {
        Ok(Ok(())) => Ok(()),
        Ok(Err(error)) => Err(anyhow!(error)),
        Err(mpsc::RecvTimeoutError::Timeout) => Err(anyhow!("Terminal write timed out")),
        Err(mpsc::RecvTimeoutError::Disconnected) => Err(anyhow!("Terminal writer stopped")),
    }
}
