use super::*;
use crate::services::process_guard;
use std::{process::Stdio, time::Duration};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};

async fn start(script: &str) -> (AcpProcess, BufReader<tokio::process::ChildStdout>) {
    let mut command = tokio::process::Command::new("sh");
    command
        .args(["-c", script])
        .stdout(Stdio::piped())
        .kill_on_drop(true);
    process_guard::configure_command(command.as_std_mut());
    let mut child = command.spawn().unwrap();
    let guard = super::super::attach_guard(&child).unwrap();
    let stdout = child.stdout.take().unwrap();
    (AcpProcess::new(child, guard), BufReader::new(stdout))
}

#[tokio::test]
async fn stopping_adapter_terminates_descendants_holding_its_pipes() {
    let (process, mut stdout) = start("sleep 30 & printf 'ready\\n'; wait").await;
    let mut ready = String::new();
    tokio::time::timeout(Duration::from_secs(3), stdout.read_line(&mut ready))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(ready, "ready\n");
    let status = tokio::time::timeout(Duration::from_secs(3), process.kill())
        .await
        .unwrap()
        .unwrap();
    assert!(!status.success());
    let mut tail = String::new();
    tokio::time::timeout(Duration::from_secs(3), stdout.read_to_string(&mut tail))
        .await
        .expect("descendant kept pipe open after adapter stop")
        .unwrap();
}

#[tokio::test]
async fn adapter_natural_exit_reaps_descendants_and_keeps_original_exit_status() {
    let (process, mut stdout) = start("sleep 30 & printf finished; exit 7").await;
    let status = tokio::time::timeout(Duration::from_secs(3), process.wait())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(status.code(), Some(7));
    let mut output = String::new();
    tokio::time::timeout(Duration::from_secs(3), stdout.read_to_string(&mut output))
        .await
        .expect("descendant survived adapter exit")
        .unwrap();
    assert_eq!(output, "finished");
}

#[tokio::test]
async fn dropping_process_owner_cancels_without_a_pending_waiter() {
    let (process, mut stdout) = start("sleep 30 & printf 'ready\\n'; wait").await;
    let mut ready = String::new();
    tokio::time::timeout(Duration::from_secs(3), stdout.read_line(&mut ready))
        .await
        .unwrap()
        .unwrap();
    drop(process);
    let mut output = String::new();
    tokio::time::timeout(Duration::from_secs(3), stdout.read_to_string(&mut output))
        .await
        .expect("dropped owner leaked its process tree")
        .unwrap();
}
