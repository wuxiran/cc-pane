use std::path::PathBuf;
use std::time::Duration;

use clap::{ArgGroup, Parser, Subcommand, ValueEnum};

use crate::commands::{self, CommandContext};
use crate::discovery::{data_dir_candidates, DataDirMode};
use crate::proxy;

#[derive(Debug, Parser)]
#[command(name = "cc-panes-ctl", about = "CC-Panes control-plane CLI")]
pub struct Cli {
    #[arg(long, conflicts_with_all = ["release", "auto", "data_dir"])]
    dev: bool,
    #[arg(long, conflicts_with_all = ["dev", "auto", "data_dir"])]
    release: bool,
    #[arg(long, conflicts_with_all = ["dev", "release", "data_dir"])]
    auto: bool,
    #[arg(long, value_name = "PATH", conflicts_with_all = ["dev", "release", "auto"])]
    data_dir: Option<PathBuf>,
    /// Emit machine-readable output. Place before the subcommand.
    #[arg(long)]
    json: bool,
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Print the clean worktree HEAD and tree IDs for a code review.
    ReviewTree { path: PathBuf },
    /// Merge an approved linked worktree, only onto the named unchanged base.
    MergeReviewed {
        target: PathBuf,
        source: PathBuf,
        #[arg(long)]
        reviewer: String,
        #[arg(long)]
        expected_head: String,
    },
    /// Revert a reviewed merge at HEAD without rewriting history.
    UndoReviewed {
        target: PathBuf,
        #[arg(long)]
        merge: String,
    },

    /// Use Codex App Server directly (independent of the desktop daemon).
    Codex {
        #[command(subcommand)]
        command: crate::codex::CodexCommand,
    },
    /// Report orchestrator and daemon lifecycle for the selected instance(s).
    Status,
    /// Inspect and control daemon-hosted terminal sessions.
    Sessions {
        #[command(subcommand)]
        command: SessionsCommand,
    },
    /// Inspect and update task bindings through MCP.
    Bindings {
        #[command(subcommand)]
        command: BindingsCommand,
    },
    /// SSH machines saved in the Devices view: list, check (OS / running CC-Panes), open a shell.
    Machines {
        #[command(subcommand)]
        command: MachinesCommand,
    },
    /// Send a file to paired phones (CC-Panes App). Works without the desktop app running.
    Send {
        /// File path (relative paths resolve against the current directory).
        path: String,
        /// Note shown in the phone notification.
        #[arg(long)]
        note: Option<String>,
        /// Only this paired device (token id or device name); default: all paired devices.
        #[arg(long)]
        device: Option<String>,
    },
    /// Launch a registered project through the orchestrator.
    #[command(group(
        ArgGroup::new("launch_input")
            .required(true)
            .args(["prompt", "resume"])
    ))]
    Launch {
        project: String,
        #[arg(long, conflicts_with = "resume")]
        prompt: Option<String>,
        #[arg(long, value_name = "SESSION_ID", conflicts_with = "prompt")]
        resume: Option<String>,
        #[arg(long, value_name = "TOOL")]
        cli: Option<String>,
        #[arg(long, value_name = "local|wsl|ssh")]
        runtime: Option<String>,
        #[arg(long)]
        title: Option<String>,
    },
    /// List MCP tools discovered at runtime.
    Tools {
        #[arg(long, value_name = "NAME")]
        schema: Option<String>,
    },
    /// Call any MCP tool.
    Call {
        tool: String,
        #[arg(long = "json", value_name = "OBJECT", conflicts_with = "arg")]
        arguments_json: Option<String>,
        #[arg(long = "arg", value_name = "KEY=VALUE")]
        arg: Vec<String>,
    },
    /// Run a command; with --heavy, take a slot from the CC-Panes heavy-job gate first.
    ///
    /// Usage: cc-panes-ctl run [--heavy] [--label NAME] -- <cmd> [args...]
    /// Gate off / unreachable / no session id → plain exec. Exit code is the child's.
    Run {
        /// Queue for a heavy-job slot before running (compile / test / repo-wide grep).
        #[arg(long)]
        heavy: bool,
        /// Short label shown in the resource manager instead of the normalized command.
        #[arg(long, value_name = "NAME")]
        label: Option<String>,
        /// The command to run, after `--`.
        #[arg(required = true, last = true, value_name = "CMD")]
        cmd: Vec<String>,
    },
    /// Internal pipe protocol used by the native WSL runner. Never executes commands.
    #[command(hide = true)]
    GateHold {
        #[arg(long)]
        label: Option<String>,
        #[arg(required = true, last = true)]
        cmd: Vec<String>,
    },
    /// Run a resilient stdio MCP proxy for Claude Code or Codex.
    McpProxy {
        #[arg(long, value_name = "ID")]
        launch_id: Option<String>,
        #[arg(long, default_value_t = 3000)]
        startup_wait_ms: u64,
    },
    /// Run a host stdio MCP server on behalf of a CLI inside WSL (spec comes from the environment).
    #[command(hide = true)]
    McpHostStdio,
    /// Serve file and command tools of a remote workspace over stdio MCP (used by Claude sessions).
    #[command(hide = true)]
    RemoteMcp {
        /// Local placeholder directory of the remote workspace.
        #[arg(long, value_name = "DIR")]
        workspace: PathBuf,
    },
}

#[derive(Debug, Subcommand)]
enum MachinesCommand {
    /// List saved SSH machines (no credentials).
    List,
    /// Test SSH reachability, detect the remote OS and a running CC-Panes.
    Check {
        /// Machine id or name.
        machine: String,
    },
    /// Open a shell tab on the machine in CC-Panes.
    Open {
        /// Machine id or name.
        machine: String,
        /// Remote directory (default: the machine's default path, else ~).
        #[arg(long)]
        cwd: Option<String>,
        /// One-line command to submit once the shell is ready.
        #[arg(long)]
        command: Option<String>,
        #[arg(long)]
        title: Option<String>,
    },
}

#[derive(Debug, Subcommand)]
enum SessionsCommand {
    List,
    Read {
        id: String,
        #[arg(long, default_value_t = 200)]
        lines: usize,
    },
    Submit {
        id: String,
        text: String,
    },
    Write {
        id: String,
        #[arg(long)]
        key: ControlKey,
    },
    Kill {
        id: String,
    },
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum ControlKey {
    Esc,
    CtrlC,
    CtrlD,
    Cr,
}

impl ControlKey {
    fn bytes(self) -> &'static str {
        match self {
            Self::Esc => "\x1b",
            Self::CtrlC => "\x03",
            Self::CtrlD => "\x04",
            Self::Cr => "\r",
        }
    }
}

#[derive(Debug, Subcommand)]
enum BindingsCommand {
    List {
        #[arg(long)]
        stale: bool,
    },
    Close {
        id: String,
        #[arg(long, value_enum, default_value_t = BindingTerminalStatus::Completed)]
        status: BindingTerminalStatus,
        #[arg(long, default_value_t = 100)]
        progress: i32,
        #[arg(long)]
        summary: Option<String>,
        #[arg(long)]
        exit_code: Option<i32>,
        #[arg(long)]
        force_offline_db: bool,
    },
    Reconcile {
        #[arg(
            long,
            conflicts_with = "plan_path",
            required_unless_present = "plan_path"
        )]
        leader_id: Option<String>,
        #[arg(
            long,
            conflicts_with = "leader_id",
            required_unless_present = "leader_id"
        )]
        plan_path: Option<String>,
        #[arg(long)]
        verbose: bool,
        #[arg(long)]
        force_offline_db: bool,
    },
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum BindingTerminalStatus {
    Completed,
    Failed,
}

impl BindingTerminalStatus {
    fn as_str(self) -> &'static str {
        match self {
            Self::Completed => "completed",
            Self::Failed => "failed",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CliExit {
    pub code: i32,
    pub message: String,
}

impl CliExit {
    pub(crate) fn source(message: impl Into<String>) -> Self {
        Self {
            code: 2,
            message: message.into(),
        }
    }

    pub(crate) fn argument(message: impl Into<String>) -> Self {
        Self {
            code: 3,
            message: message.into(),
        }
    }

    pub(crate) fn conflict(message: impl Into<String>) -> Self {
        Self {
            code: 4,
            message: message.into(),
        }
    }

    /// 透传子进程退出码：不打印任何错误（子进程自己已经输出了）。
    pub(crate) fn silent(code: i32) -> Self {
        Self {
            code,
            message: String::new(),
        }
    }
}

pub fn execute(cli: Cli) -> Result<(), CliExit> {
    let context = CommandContext {
        mode: data_mode(&cli),
        json: cli.json,
        launch_id: std::env::var("CC_PANES_LAUNCH_ID").ok(),
    };
    match cli.command {
        Command::ReviewTree { path } => commands::review::inspect(&path),
        Command::MergeReviewed {
            target,
            source,
            reviewer,
            expected_head,
        } => commands::review::merge(&context, &target, &source, &expected_head, &reviewer),
        Command::UndoReviewed { target, merge } => commands::review::undo(&target, &merge),
        Command::Codex { command } => crate::codex::execute(command, cli.json),
        Command::Status => commands::status(&context),
        Command::Sessions { command } => match command {
            SessionsCommand::List => commands::sessions_list(&context),
            SessionsCommand::Read { id, lines } => commands::sessions_read(&context, &id, lines),
            SessionsCommand::Submit { id, text } => commands::sessions_submit(&context, &id, &text),
            SessionsCommand::Write { id, key } => {
                commands::sessions_write(&context, &id, key.bytes())
            }
            SessionsCommand::Kill { id } => commands::sessions_kill(&context, &id),
        },
        Command::Bindings { command } => match command {
            BindingsCommand::List { stale } => commands::bindings_list(&context, stale),
            BindingsCommand::Close {
                id,
                status,
                progress,
                summary,
                exit_code,
                force_offline_db,
            } => commands::bindings_close(
                &context,
                &id,
                status.as_str(),
                progress,
                summary,
                exit_code,
                force_offline_db,
            ),
            BindingsCommand::Reconcile {
                leader_id,
                plan_path,
                verbose,
                force_offline_db,
            } => commands::bindings_reconcile(
                &context,
                leader_id.as_deref(),
                plan_path.as_deref(),
                verbose,
                force_offline_db,
            ),
        },
        Command::Launch {
            project,
            prompt,
            resume,
            cli,
            runtime,
            title,
        } => commands::launch(&context, &project, prompt, resume, cli, runtime, title),
        Command::Machines { command } => match command {
            MachinesCommand::List => commands::machines::list(&context),
            MachinesCommand::Check { machine } => commands::machines::check(&context, &machine),
            MachinesCommand::Open {
                machine,
                cwd,
                command,
                title,
            } => commands::machines::open(&context, &machine, cwd, command, title),
        },
        Command::Send { path, note, device } => commands::send::send(&context, &path, note, device),
        Command::Tools { schema } => commands::tools(&context, schema.as_deref()),
        Command::Call {
            tool,
            arguments_json,
            arg,
        } => commands::call(&context, &tool, arguments_json.as_deref(), &arg),
        Command::GateHold { label, cmd } => {
            commands::run::hold_gate(&context, label.as_deref(), &cmd)
        }
        Command::Run { heavy, label, cmd } => {
            commands::run::run(&context, heavy, label.as_deref(), &cmd)
        }
        Command::McpProxy {
            launch_id,
            startup_wait_ms,
        } => execute_proxy(&context, launch_id, startup_wait_ms),
        Command::McpHostStdio => commands::host_stdio::run(),
        Command::RemoteMcp { workspace } => {
            commands::remote_mcp::run(&single_data_dir(&context, "remote-mcp")?, &workspace)
        }
    }
}

fn execute_proxy(
    context: &CommandContext,
    launch_id: Option<String>,
    startup_wait_ms: u64,
) -> Result<(), CliExit> {
    proxy::run_stdio(
        single_data_dir(context, "mcp-proxy")?,
        launch_id.or_else(|| context.launch_id.clone()),
        Duration::from_millis(startup_wait_ms),
    )
    .map_err(|error| CliExit::source(format!("mcp-proxy 失败: {error}")))
}

fn single_data_dir(context: &CommandContext, command: &str) -> Result<PathBuf, CliExit> {
    let mut selected =
        data_dir_candidates(&context.mode).map_err(|error| CliExit::argument(error.to_string()))?;
    if selected.len() != 1 {
        return Err(CliExit::argument(format!(
            "{command} 需要唯一数据目录；请使用 --dev、--release、--data-dir，\
             或设置 CC_PANES_DATA_DIR"
        )));
    }
    Ok(selected.remove(0).path)
}

fn data_mode(cli: &Cli) -> DataDirMode {
    if let Some(path) = cli.data_dir.as_ref() {
        DataDirMode::Custom(path.clone())
    } else if cli.dev {
        DataDirMode::Dev
    } else if cli.release {
        DataDirMode::Release
    } else {
        DataDirMode::Auto
    }
}

#[cfg(test)]
#[path = "cli_prompt_tests.rs"]
mod prompt_tests;

#[cfg(test)]
#[path = "cli_tests.rs"]
mod tests;
