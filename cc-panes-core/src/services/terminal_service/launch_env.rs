//! 会话实际是用什么启动的：启动程序与配置目录（终端状态栏展示用）。
//!
//! 启动后不变，所以按会话查询，不放进反复推送的 `SessionStatusInfo`。

use super::*;

/// 会话启动时记下的事实；之后改设置不影响已经在跑的会话。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionLaunchEnv {
    /// 启动程序的短名（去掉目录与扩展名），如 `claude` 或某个包装器的名字。
    pub launcher: String,
    /// 启动程序的完整路径或命令。
    pub command: String,
    /// 配置目录。`None` = 不知道：自定义启动程序可能在内部换目录，从启动参数看不出来。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config_dir: Option<String>,
    /// `config_dir` 来自 CLI 实际写出的会话记录，而不是按启动参数推算。
    #[serde(default)]
    pub config_dir_observed: bool,
    /// 按 transcript 路径恢复的会话：文件留在原来的目录里，它的位置说明不了这次用的配置目录。
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub resumed_by_path: bool,
}

impl SessionLaunchEnv {
    /// 本机会话的启动信息。`executable_override` 是用户配的启动命令；没配时 `command` 是解析结果
    /// （Windows 上可能是 `node.exe`），所以短名取 CLI 自己的可执行文件名。
    pub(super) fn for_local(
        cli_id: &str,
        executable_override: Option<&str>,
        command: &str,
        env_vars: &HashMap<String, String>,
        env_remove: &[String],
    ) -> Option<Self> {
        let descriptor = cc_cli_adapters::descriptor::descriptor_for(cli_id)?;
        let custom = executable_override
            .map(str::trim)
            .filter(|value| !value.is_empty());
        let config_dir = descriptor.home.as_ref().and_then(|home| {
            config_dir_at_launch(
                home,
                custom.is_some(),
                env_vars,
                env_remove,
                std::env::var(home.dir_env_var).ok(),
                dirs::home_dir(),
            )
        });
        Some(Self {
            launcher: custom.map_or_else(|| descriptor.executable.to_string(), launcher_name),
            command: custom.unwrap_or(command).to_string(),
            config_dir: config_dir.map(|dir| dir.display().to_string()),
            config_dir_observed: false,
            resumed_by_path: false,
        })
    }

    pub(super) fn with_resumed_by_path(mut self, resumed_by_path: bool) -> Self {
        self.resumed_by_path = resumed_by_path;
        self
    }

    /// 用 CLI 实际写出的会话记录路径校正配置目录；认不出的路径不改。
    pub fn observe_transcript(&mut self, transcript_path: &str) {
        if self.resumed_by_path {
            return;
        }
        let path = Path::new(transcript_path.trim());
        let Some((cli_id, root)) = crate::services::session_index_service::root_of_transcript(path)
        else {
            return;
        };
        let subdir = cc_cli_adapters::descriptor::descriptor_for(cli_id)
            .and_then(|descriptor| descriptor.home.as_ref())
            .and_then(|home| home.transcript_subdir);
        let Some(subdir) = subdir.filter(|subdir| root.ends_with(subdir)) else {
            return;
        };
        let depth = Path::new(subdir).components().count();
        if let Some(dir) = root.ancestors().nth(depth) {
            self.config_dir = Some(dir.display().to_string());
            self.config_dir_observed = true;
        }
    }
}

/// 启动命令的短名。命令可能来自另一种系统的写法，两种分隔符都认。
fn launcher_name(command: &str) -> String {
    let name = command.rsplit(['/', '\\']).next().unwrap_or(command);
    let lower = name.to_ascii_lowercase();
    [".exe", ".cmd", ".bat", ".ps1"]
        .iter()
        .find(|ext| lower.len() > ext.len() && lower.ends_with(*ext))
        .map_or(name, |ext| &name[..name.len() - ext.len()])
        .to_string()
}

/// 会话环境里设了就用它；自定义启动程序不推算；否则取进程环境（没被摘掉时）或默认目录。
fn config_dir_at_launch(
    home: &cc_cli_adapters::descriptor::HomeDescriptor,
    custom_launcher: bool,
    env_vars: &HashMap<String, String>,
    env_remove: &[String],
    process_env_dir: Option<String>,
    user_home: Option<PathBuf>,
) -> Option<PathBuf> {
    let nonblank = |value: &String| !value.trim().is_empty();
    if let Some(dir) = env_vars.get(home.dir_env_var).filter(|v| nonblank(v)) {
        return Some(PathBuf::from(dir.trim()));
    }
    if custom_launcher {
        return None;
    }
    let removed = env_remove.iter().any(|name| name == home.dir_env_var);
    if let Some(dir) = process_env_dir.filter(nonblank).filter(|_| !removed) {
        return Some(PathBuf::from(dir.trim()));
    }
    let rel = if home.default_rel_home.is_empty() {
        home.data_subdir?
    } else {
        home.default_rel_home
    };
    user_home.map(|dir| dir.join(rel))
}

impl TerminalService {
    /// 会话的启动信息；普通 shell、WSL / SSH 会话与未知会话返回 `None`。
    pub fn get_session_launch_env(&self, session_id: &str) -> Option<SessionLaunchEnv> {
        self.lock_session_tables()
            .ok()?
            .get(session_id)?
            .1
            .launch_env
            .clone()
    }
}

#[cfg(test)]
#[path = "launch_env_tests.rs"]
mod tests;
