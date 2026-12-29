//! 本机 PTY 在 daemon、桌面或 Web 进程内创建。统一在真正启动的一侧读取绑定，
//! 不接受客户端提供的可执行路径，也不让 daemon 创建或迁移主库。
use super::*;
use crate::repository::{daemon_follower_window, Database, HistoryRepository, LauncherBinding};
use crate::services::agent_transcript::claude_codex::find_claude_file;

pub(super) fn history(paths: &AppPaths) -> Option<HistoryRepository> {
    let path = paths.database_path();
    if !path.is_file() {
        return None;
    }
    match Database::open_follower(&path, daemon_follower_window()) {
        Ok(opened) if opened.schema_version >= 57 => {
            Some(HistoryRepository::new(Arc::new(opened.database)))
        }
        Ok(_) => None, // 旧桌面尚未迁移
        Err(error) => {
            warn!(%error, "launch history unavailable");
            None
        }
    }
}

pub(super) fn resolve(
    repo: Option<&HistoryRepository>,
    scope: &LaunchScope<'_>,
) -> Result<LauncherBinding> {
    if scope.runtime != LaunchRuntime::Local {
        return Ok(LauncherBinding::default());
    }
    let (Some(repo), Some(id)) = (repo, scope.resume_id) else {
        return Ok(LauncherBinding::default());
    };
    let binding = repo
        .local_launcher(scope.cli_tool.as_id(), id)
        .map_err(anyhow::Error::msg)?
        .unwrap_or_default();
    prepare(binding, scope.cli_tool, id).inspect_err(|_| {
        let launch = scope
            .launch_id
            .map(str::to_owned)
            .unwrap_or_else(|| Uuid::new_v4().to_string());
        if let Err(error) = repo.record_preflight_failure(&launch, scope.project_path, id) {
            warn!(%launch, %error, "could not persist failed resume preflight");
        }
    })
}

// 准备后的 command 是优先使用的启动器，root 仅在回退时覆盖 Claude 的配置目录。
fn prepare(mut binding: LauncherBinding, cli: CliTool, id: &str) -> Result<LauncherBinding> {
    if cli != CliTool::Claude {
        binding.root = None;
    }
    if let Some(root) = &binding.root {
        let projects = Path::new(root).join("projects");
        anyhow::ensure!(
            !id.contains(['/', '\\']) && projects.is_absolute()
                && find_claude_file(id, [projects.as_path()]).is_some(),
            "无法恢复会话 {id}：在 {}/projects/* 下找不到 {id}.jsonl 或无法访问。原启动器：{}。请检查账号目录和文件权限。",
            root, binding.command.as_deref().unwrap_or("未知")
        );
    }
    if let Some(command) = &binding.command {
        let path = Path::new(command);
        // Windows npm shim 有时被展开成 node.exe + 入口脚本。只重放解释器会丢入口。
        let interpreter = cfg!(windows)
            && path
                .file_name()
                .is_some_and(|name| name.eq_ignore_ascii_case("node.exe"));
        if !interpreter && path.is_absolute() && which::which(path).is_ok() {
            binding.root = None;
        } else {
            warn!(%command, "recorded launcher is unavailable, using current launcher");
            binding.command = None;
        }
    }
    Ok(binding)
}

pub(super) fn apply_root(
    binding: &LauncherBinding,
    env: &mut HashMap<String, String>,
    remove: &mut Vec<String>,
) {
    if let Some(root) = &binding.root {
        const KEY: &str = "CLAUDE_CONFIG_DIR";
        remove.retain(|key| !key.eq_ignore_ascii_case(KEY));
        env.insert(KEY.to_string(), root.clone());
    }
}

// 桌面通常先写启动行，编排和部分恢复入口会等 create_session 返回后再写。
// 后一种情况不能在启动线程里等，且不能提前插入一条缺供应商/账号信息的占位行。
pub(super) fn after_history_insert(
    pty: &str,
    write: impl Fn() -> std::result::Result<bool, String> + Send + 'static,
) {
    match write() {
        Ok(true) => return,
        Err(error) => {
            warn!(%pty, %error, "launch history write failed");
            return;
        }
        Ok(false) => {}
    }
    let session = pty.to_owned();
    let result = std::thread::Builder::new()
        .name("launch-history".into())
        .spawn(move || {
            for delay in [50, 100, 200, 400, 800, 1600] {
                std::thread::sleep(std::time::Duration::from_millis(delay));
                match write() {
                    Ok(true) => return,
                    Ok(false) => continue,
                    Err(error) => {
                        warn!(%session, %error, "launch history retry failed");
                        return;
                    }
                }
            }
            warn!(%session, "launch history row did not arrive");
        });
    if let Err(error) = result {
        warn!(%pty, %error, "could not start launch history retry");
    }
}

pub(super) fn record(
    repo: Option<HistoryRepository>,
    scope: &LaunchScope<'_>,
    pty: &str,
    command: String,
    snapshot: String,
) {
    let (Some(repo), Some(launch)) = (repo, scope.launch_id) else {
        return;
    };
    let path = Path::new(&command);
    let command = if path.is_absolute() {
        command
    } else if path.components().count() > 1 {
        Path::new(scope.local_cwd)
            .join(path)
            .to_string_lossy()
            .into_owned()
    } else {
        which::which(path)
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or(command)
    };
    let local = scope.runtime == LaunchRuntime::Local;
    let cli = scope.cli_tool;
    let launch = launch.to_owned();
    let session = pty.to_owned();
    let resume = scope.resume_id.map(str::to_owned);
    after_history_insert(pty, move || {
        if local
            && !repo.record_local_launcher(
                &launch,
                &session,
                cli.as_id(),
                &command,
                resume.as_deref(),
            )?
        {
            return Ok(false);
        }
        repo.record_snapshot(&launch, &session, &snapshot)
    });
}

#[cfg(test)]
#[path = "resume_launcher_tests.rs"]
mod tests;
