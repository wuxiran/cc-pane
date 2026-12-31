//! `cc-panes-ctl remote-mcp`：远程工作空间的 stdio MCP server（docs/126）。
//!
//! 每次调用各跑一个线程，长命令不挡住读文件。stdin 关闭或收到终止信号（Claude 退出、关标签）时
//! 结束远端的前台命令、等写入收尾再退出；后台任务在远端独立运行，不受影响。

use std::io::{BufRead, Write};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use cc_panes_core::services::remote_workspace::{open, rpc::Server};
use serde_json::Value;

use crate::cli::CliExit;

/// 退出前等在途调用的上限。
const SHUTDOWN_LIMIT: Duration = Duration::from_secs(10);

pub(crate) fn run(data_dir: &Path, workspace: &Path) -> Result<(), CliExit> {
    let tools = open(data_dir, workspace)
        .map_err(|error| CliExit::source(format!("remote-mcp 失败: {error:#}")))?;
    let server = Arc::new(Server::new(tools));
    exit_cleanly_on_signals(server.clone());
    let output = Arc::new(Mutex::new(std::io::stdout()));
    for line in std::io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        let Some(request) = server.accept(&line) else {
            continue;
        };
        let send = {
            let output = output.clone();
            move |response: Value| {
                if let Ok(mut output) = output.lock() {
                    let _ = writeln!(output, "{response}").and_then(|()| output.flush());
                }
            }
        };
        let worker = server.clone();
        // 系统不给线程就结束进程：Claude 会报告工具断开，好过请求悄悄没有回应
        std::thread::Builder::new()
            .name("remote-mcp-call".into())
            .spawn(move || worker.answer(request, send))
            .map_err(|error| CliExit::source(format!("remote-mcp 失败: {error}")))?;
    }
    server.shutdown(SHUTDOWN_LIMIT);
    Ok(())
}

/// 关标签时终端会向整组进程发 SIGHUP，Claude 退出时会发 SIGTERM，默认处理是立刻死掉。
#[cfg(unix)]
fn exit_cleanly_on_signals(server: Arc<Server>) {
    use tokio::signal::unix::{signal, SignalKind};
    let _ = std::thread::Builder::new()
        .name("remote-mcp-signals".into())
        .spawn(move || {
            let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            else {
                return;
            };
            let received = runtime.block_on(async {
                let mut hangup = signal(SignalKind::hangup())?;
                let mut terminate = signal(SignalKind::terminate())?;
                tokio::select! {
                    _ = hangup.recv() => {}
                    _ = terminate.recv() => {}
                }
                std::io::Result::Ok(())
            });
            if received.is_ok() {
                server.shutdown(SHUTDOWN_LIMIT);
                std::process::exit(0);
            }
        });
}

/// Windows 上没有对应的信号，靠 stdin 关闭。
#[cfg(not(unix))]
fn exit_cleanly_on_signals(_server: Arc<Server>) {}
