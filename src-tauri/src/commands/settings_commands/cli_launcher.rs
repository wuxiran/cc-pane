//! Version probes must drain both pipes while the child runs, and the deadline
//! must include pipe EOF (a launcher may leave inherited pipes in a descendant).
use crate::utils::AppResult;
use cc_cli_adapters::{no_window_command, normalize_cli_command};
use std::io;
use std::process::{Output, Stdio};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt};

const MAX_STREAM_BYTES: usize = 512 * 1024;

pub(super) async fn probe(
    command: String,
    version_args: Option<Vec<String>>,
    timeout: Duration,
) -> AppResult<String> {
    let command = normalize_cli_command(&command);
    if command.is_empty() {
        return Err("CLI command is empty".into());
    }
    let args = version_args.unwrap_or_else(|| vec!["--version".to_string()]);
    let mut child = tokio::process::Command::from(no_window_command(command))
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|error| format!("Failed to start CLI command: {error}"))?;
    let stdout = child.stdout.take().expect("stdout was piped");
    let stderr = child.stderr.take().expect("stderr was piped");
    let capture = async {
        let (status, stdout, stderr) =
            tokio::try_join!(child.wait(), read_output(stdout), read_output(stderr))?;
        Ok::<_, io::Error>(Output {
            status,
            stdout,
            stderr,
        })
    };
    let result = tokio::time::timeout(timeout, capture)
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "CLI command timed out"))
        .and_then(|result| result);
    match result {
        Ok(output) => display_output(output),
        Err(error) => {
            // Explicitly reap the probe itself. Descendants may be an existing
            // CLI's daemon, so do not kill an entire process group.
            let _ = child.kill().await;
            Err(format!("Failed to read CLI output: {error}").into())
        }
    }
}

async fn read_output(reader: impl AsyncRead + Unpin) -> io::Result<Vec<u8>> {
    let mut output = Vec::new();
    reader
        .take(MAX_STREAM_BYTES as u64 + 1)
        .read_to_end(&mut output)
        .await?;
    if output.len() > MAX_STREAM_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::FileTooLarge,
            format!("CLI command output limit exceeded ({MAX_STREAM_BYTES} bytes per stream)"),
        ));
    }
    Ok(output)
}

fn display_output(output: Output) -> AppResult<String> {
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let text = super::first_non_empty([stdout.trim(), stderr.trim()])
        .unwrap_or_else(|| "Command completed without output".to_string());
    let text = super::truncate_cli_launcher_output(&text);
    if !output.status.success() {
        let status = output
            .status
            .code()
            .map_or_else(|| "signal".into(), |code| code.to_string());
        return Err(format!("CLI command exited with {status}: {text}").into());
    }
    Ok(text)
}

#[cfg(all(test, unix))]
#[path = "cli_launcher_tests.rs"]
mod tests;
