//! `cc-panes-ctl remote-mcp`：远程工作空间的 stdio MCP server（docs/126）。
//!
//! 每次调用各跑一个线程，长命令不挡住读文件。stdin 关闭（Claude 退出）即结束进程；
//! 后台任务在远端独立运行，不受影响。

use std::io::{BufRead, Stdout, Write};
use std::path::Path;
use std::sync::{Arc, Mutex};

use cc_panes_core::services::remote_workspace::{open, rpc, tools::RemoteTools};

use crate::cli::CliExit;

pub(crate) fn run(data_dir: &Path, workspace: &Path) -> Result<(), CliExit> {
    let tools = open(data_dir, workspace)
        .map_err(|error| CliExit::source(format!("remote-mcp 失败: {error:#}")))?;
    let tools = Arc::new(tools);
    let output = Arc::new(Mutex::new(std::io::stdout()));
    for line in std::io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        let line: Arc<str> = line.into();
        let (tools_ref, output_ref, line_ref) = (tools.clone(), output.clone(), line.clone());
        let spawned = std::thread::Builder::new()
            .name("remote-mcp-call".into())
            .spawn(move || answer(&tools_ref, &output_ref, &line_ref));
        // 系统不给线程时就地执行：慢一点，但请求不会没有回应
        if spawned.is_err() {
            answer(&tools, &output, &line);
        }
    }
    Ok(())
}

fn answer(tools: &RemoteTools, output: &Mutex<Stdout>, line: &str) {
    let Some(response) = rpc::handle(tools, line) else {
        return;
    };
    if let Ok(mut output) = output.lock() {
        let _ = writeln!(output, "{response}").and_then(|()| output.flush());
    }
}
