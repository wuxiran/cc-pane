//! WSL 会话的 worktree 分叉：git 全程在发行版内跑，宿主只负责拼脚本、解析结果、换算路径。
//!
//! 不走 `\\wsl.localhost` 上的 Windows git：慢，且会被 git 判成 dubious ownership。

use super::WorktreeService;
use crate::utils::{error_codes as EC, AppError, AppResult};
use std::collections::HashMap;
use std::process::Output;
use std::time::Duration;

/// `.gitattributes` 固定 LF；渲染时仍会去掉 `\r`，免得换行被改写后 bash 直接报错。
const GUEST_SCRIPT: &str = include_str!("wsl_fork.sh");
const RESULT_MARK: &str = "@@ccpanes-fork:";
/// 脚本自己的截止时间：到点由发行版内回滚。/mnt 下检出大仓库很慢，给足时间。
const GUEST_DEADLINE: Duration = Duration::from_secs(240);
/// 宿主兜底：脚本截止 + 回滚 45 秒 + 发行版冷启动。
#[cfg_attr(not(windows), allow(dead_code))]
const HOST_TIMEOUT: Duration = Duration::from_secs(360);

/// 发行版内建好的分叉目录。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WslForkWorktree {
    pub distro: String,
    /// 分叉会话的 cwd（guest 路径；源会话在仓库子目录时也在对应子目录）。
    pub guest_cwd: String,
    /// 同一目录的宿主路径，作为新标签的项目路径。
    pub host_cwd: String,
}

/// 一次分叉的参数，路径与名字都已是 guest 形式。
#[derive(Debug, Clone)]
pub(super) struct ForkPlan {
    pub(super) guest_cwd: String,
    pub(super) name: String,
    pub(super) branch: String,
    pub(super) deadline: Duration,
}

impl ForkPlan {
    /// 命名与本机分叉一致：`<repo>-worktrees/chat-<uuid>`，分支 `fork/chat-<uuid>`。
    pub(super) fn new(guest_cwd: String) -> Self {
        let name = format!("chat-{}", uuid::Uuid::new_v4());
        Self {
            guest_cwd,
            branch: format!("fork/{name}"),
            name,
            deadline: GUEST_DEADLINE,
        }
    }

    pub(super) fn script(&self) -> String {
        use cc_panes_paths::posix_quote;
        format!(
            "ccp_mark={}\nccp_cwd={}\nccp_name={}\nccp_branch={}\nccp_deadline={}\n{}",
            posix_quote(RESULT_MARK),
            posix_quote(&self.guest_cwd),
            posix_quote(&self.name),
            posix_quote(&self.branch),
            self.deadline.as_secs(),
            GUEST_SCRIPT.replace('\r', "")
        )
    }
}

impl WorktreeService {
    /// 在 `distro`（缺省取默认发行版）内为 `cwd` 建分叉 worktree。源目录与 index 不变。
    pub fn fork_chat_worktree_in_wsl(
        &self,
        distro: Option<&str>,
        cwd: &str,
    ) -> AppResult<WslForkWorktree> {
        let distro = resolve_distro(distro)?;
        let plan = ForkPlan::new(guest_source_cwd(cwd, &distro)?);
        let output = run_in_distro(&distro, plan.script())
            .map_err(|error| host_error(&error, &distro, &plan))?;
        let guest_cwd = parse_result(&output, &distro, &plan)?;
        Ok(WslForkWorktree {
            host_cwd: host_path(&guest_cwd, &distro),
            guest_cwd,
            distro,
        })
    }
}

/// 源会话目录 → guest 路径。接受 guest 路径、`~`、盘符路径和本发行版的 UNC。
pub(super) fn guest_source_cwd(cwd: &str, distro: &str) -> AppResult<String> {
    let cwd = cwd.trim();
    if matches!(cwd, "~" | "~/") || (cwd.starts_with("~/") && !cwd.contains(char::is_control)) {
        return Ok(cwd.to_string());
    }
    let foreign = cc_panes_paths::parse_wsl_unc(cwd)
        .is_some_and(|(owner, _)| !owner.eq_ignore_ascii_case(distro));
    let guest = cc_panes_paths::to_wsl_posix(cwd, cc_panes_paths::DEFAULT_WSL_MOUNT_ROOT);
    match guest {
        Some(guest) if !foreign && !guest.contains(char::is_control) => Ok(guest),
        _ => Err(AppError::coded(
            "FORK_INVALID_REQUEST",
            format!("Fork source is not a directory of WSL distro {distro}: {cwd}"),
        )),
    }
}

/// guest 路径 → 宿主路径：挂载盘还原成盘符，其余走 UNC。
pub(super) fn host_path(guest: &str, distro: &str) -> String {
    match cc_panes_paths::mnt_drive_letter(guest) {
        Some(drive) => {
            let tail = guest["/mnt/x".len()..].trim_matches('/').replace('/', "\\");
            format!("{}:\\{tail}", drive.to_ascii_uppercase())
        }
        None => cc_panes_paths::to_windows_unc(guest, distro),
    }
}

/// 从脚本输出取分叉目录；登录 shell 的 profile 可能往 stdout 打别的东西，只认带前缀的行。
pub(super) fn parse_result(output: &Output, distro: &str, plan: &ForkPlan) -> AppResult<String> {
    let stdout = decode_output(&output.stdout);
    let fields: HashMap<&str, &str> = stdout
        .lines()
        .filter_map(|line| line.strip_prefix(RESULT_MARK)?.split_once('='))
        .collect();
    let field = |key: &str| fields.get(key).copied().unwrap_or_default();
    let detail = field("detail").trim();
    let Some(status) = fields.get("status") else {
        // 脚本没跑起来：发行版不存在 / 起不来 / 没有 bash，原因在 wsl.exe 自己的输出里。
        let stderr = decode_output(&output.stderr);
        let reason = [stderr.trim(), stdout.trim()]
            .into_iter()
            .find(|text| !text.is_empty())
            .map(|text| text.split_whitespace().collect::<Vec<_>>().join(" "))
            .unwrap_or_else(|| format!("wsl.exe exited with {}", output.status));
        return Err(unavailable(distro, &reason));
    };
    if *status == "OK" && field("cwd").starts_with('/') {
        return Ok(field("cwd").to_string());
    }
    if !field("leftover").is_empty() {
        return Err(fork_error(
            EC::FORK_WSL_ROLLBACK_FAILED,
            "Fork failed and could not be fully removed from WSL",
            &[("leftover", field("leftover")), ("detail", detail)],
        ));
    }
    Err(match *status {
        "CWD_MISSING" => fork_error(
            EC::FORK_WSL_CWD_MISSING,
            "Fork source directory does not exist in WSL",
            &[("path", detail), ("distro", distro)],
        ),
        "GIT_MISSING" => fork_error(
            EC::FORK_WSL_GIT_MISSING,
            "Git is not installed in the WSL distro",
            &[("distro", distro)],
        ),
        "NOT_GIT_REPO" => fork_error(
            EC::FORK_WSL_NOT_GIT_REPO,
            "Not a Git repository for the Git inside WSL",
            &[("path", &plan.guest_cwd), ("detail", detail)],
        ),
        "NO_COMMIT" => fork_error(
            EC::FORK_WSL_NO_COMMIT,
            "The repository has no commit yet",
            &[("path", detail)],
        ),
        "BRANCH_EXISTS" => fork_error(
            EC::FORK_WSL_BRANCH_EXISTS,
            "The fork branch already exists",
            &[("branch", detail)],
        ),
        "TARGET_EXISTS" => fork_error(
            EC::FORK_WSL_TARGET_EXISTS,
            "The fork directory already exists",
            &[("path", detail)],
        ),
        "UNSUPPORTED_FILE" => fork_error(
            EC::FORK_WSL_UNSUPPORTED_FILE,
            "Cannot copy a non-regular untracked file",
            &[("path", detail)],
        ),
        "TIMEOUT" => fork_error(
            EC::FORK_WSL_TIMEOUT,
            "Creating the worktree in WSL timed out and was undone",
            &[("distro", distro)],
        ),
        _ => fork_error(
            EC::FORK_WSL_FAILED,
            "Failed to create the worktree in WSL",
            &[("detail", detail)],
        ),
    })
}

/// wsl.exe 自己的报错默认是 UTF-16LE，发行版内的输出是 UTF-8。
fn decode_output(bytes: &[u8]) -> String {
    if bytes.contains(&0) {
        let units = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes(*pair))
            .collect::<Vec<_>>();
        return String::from_utf16_lossy(&units)
            .trim_start_matches('\u{feff}')
            .to_string();
    }
    String::from_utf8_lossy(bytes).into_owned()
}

/// 宿主侧失败：wsl.exe 起不来，或等满仍无结果（此时发行版内可能还没回滚完，把名字报出来）。
fn host_error(error: &std::io::Error, distro: &str, plan: &ForkPlan) -> AppError {
    if error.kind() == std::io::ErrorKind::TimedOut {
        return fork_error(
            EC::FORK_WSL_NO_RESPONSE,
            "The WSL distro did not respond in time",
            &[("distro", distro), ("branch", &plan.branch)],
        );
    }
    unavailable(distro, &error.to_string())
}

fn unavailable(distro: &str, detail: &str) -> AppError {
    fork_error(
        EC::FORK_WSL_UNAVAILABLE,
        "The WSL distro could not run the fork",
        &[("distro", distro), ("detail", detail)],
    )
}

/// message 里也带上参数：REST 通道只传文本，不传 params。
fn fork_error(code: &str, summary: &str, params: &[(&str, &str)]) -> AppError {
    let facts = params
        .iter()
        .filter(|(_, value)| !value.is_empty())
        .map(|(key, value)| format!("{key}: {value}"))
        .collect::<Vec<_>>()
        .join("; ");
    let message = if facts.is_empty() {
        summary.to_string()
    } else {
        format!("{summary} ({facts})")
    };
    let params = params
        .iter()
        .map(|(key, value)| (key.to_string(), value.to_string()))
        .collect();
    AppError::coded_with_params(code, message, params)
}

#[cfg(windows)]
fn resolve_distro(requested: Option<&str>) -> AppResult<String> {
    if let Some(distro) = requested.map(str::trim).filter(|value| !value.is_empty()) {
        return Ok(distro.to_string());
    }
    crate::services::wsl_discovery_service::resolve_default_distro()?
        .ok_or_else(|| unavailable("WSL", "No default WSL distro found"))
}

#[cfg(windows)]
fn run_in_distro(distro: &str, script: String) -> std::io::Result<Output> {
    let wsl = which::which("wsl.exe").map_err(std::io::Error::other)?;
    let mut command = std::process::Command::new(wsl);
    command
        .args(["-d", distro, "bash", "-l", "-s"])
        .env("WSL_UTF8", "1")
        .current_dir(std::env::temp_dir());
    crate::utils::output_with_stdin(&mut command, script.into_bytes(), HOST_TIMEOUT)
}

#[cfg(not(windows))]
fn resolve_distro(_requested: Option<&str>) -> AppResult<String> {
    Err(AppError::coded(
        EC::WSL_UNSUPPORTED,
        "WSL forks are only supported on Windows",
    ))
}

#[cfg(not(windows))]
fn run_in_distro(_distro: &str, _script: String) -> std::io::Result<Output> {
    Err(std::io::ErrorKind::Unsupported.into())
}

#[cfg(test)]
#[path = "wsl_fork_tests.rs"]
mod tests;
