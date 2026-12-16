//! SSH 会话的启动命令与密码应答。

use super::*;

/// SSH 启动链没有接上的选项：参数本身多半能传，但续接 id、模型、提示词这些此前一直不经 SSH
/// 下发。请求了就记日志，不静默忽略（docs/124 约定 2）。
pub(super) const SSH_UNFORWARDED_OPTIONS: &[LaunchOption] = &[
    LaunchOption::Resume,
    LaunchOption::Fork,
    LaunchOption::Prompt,
    LaunchOption::SystemPrompt,
    LaunchOption::Model,
    LaunchOption::Effort,
    LaunchOption::Verbose,
    LaunchOption::MaxTurns,
    LaunchOption::ExtraArgs,
    LaunchOption::ScreenMode,
    LaunchOption::ReadOnly,
    LaunchOption::Headless,
    LaunchOption::NativeSettings,
];

pub(super) struct SshAuthRuntime {
    pub(super) prompt_buffer: String,
    pub(super) saved_password: String,
    pub(super) auto_response_sent: bool,
}

pub(super) fn normalize_prompt_text(data: &str) -> String {
    strip_ansi(&data.replace("\r\n", "\n").replace('\r', "\n"))
}

pub(super) fn looks_like_ssh_password_prompt(prompt: &str) -> bool {
    let lower = prompt.to_ascii_lowercase();
    !lower.contains("passphrase") && (lower.ends_with("password:") || lower.ends_with("password: "))
}

pub(super) fn ssh_password_response(password: &str) -> Vec<u8> {
    format!("{password}\r").into_bytes()
}

pub(super) fn append_ssh_session_options(args: &mut Vec<String>) {
    for option in [
        "ConnectTimeout=10",
        "ServerAliveInterval=15",
        "ServerAliveCountMax=2",
        "TCPKeepAlive=yes",
    ] {
        args.push("-o".to_string());
        args.push(option.to_string());
    }
}

impl TerminalService {
    pub(super) fn prepare_ssh_auth_runtime(
        &self,
        ssh: Option<&SshConnectionInfo>,
    ) -> Result<Option<Arc<Mutex<SshAuthRuntime>>>> {
        let Some(ssh) = ssh else {
            return Ok(None);
        };

        let Some(machine_id) = ssh.machine_id.as_deref() else {
            return Ok(None);
        };

        if ssh.auth_method != Some(crate::models::AuthMethod::Password) {
            return Ok(None);
        }

        match self
            .ssh_credential_service
            .load_connection_password(machine_id)
        {
            Ok(Some(saved_password)) => Ok(Some(Arc::new(Mutex::new(SshAuthRuntime {
                prompt_buffer: String::new(),
                saved_password,
                auto_response_sent: false,
            })))),
            Ok(None) => Ok(None),
            Err(error) => {
                warn!(
                    machine_id = %machine_id,
                    error = %error,
                    "Failed to load stored SSH password; falling back to manual prompt"
                );
                Ok(None)
            }
        }
    }

    /// 拼远端启动命令。`adapter` 为 None 时是纯 shell 会话。
    ///
    /// 参数来自适配器的 `launch_args`（docs/124 launch 组），可执行名是适配器声明的**裸名**——
    /// 这里跑的是远端机器上的命令，本机解析出的路径与用户的 executable override 都不适用。
    ///
    /// `secrets_out_of_band` 为真时（应用内 SSH2 通道），供应商环境变量
    /// **不进命令行**，作为第二个返回值交给 [`spawn_ssh_terminal`] 经独立通道写进远端 0600
    /// 临时文件——否则密钥会以明文出现在远端 shell 的 argv 里，同机其他用户 `ps` 可见。
    /// 系统 ssh 回退路径没有第二条通道，只能内联（托管供应商在该路径被拒，见 create_session）。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn build_ssh_remote_command(
        session_id: &str,
        ssh: &SshConnectionInfo,
        adapter: Option<&dyn CliToolAdapter>,
        provider_env: &HashMap<String, String>,
        provider: Option<&CliProvider>,
        yolo_mode: bool,
        session_env: &HashMap<String, String>,
        secrets_out_of_band: bool,
        adapter_options: &HashMap<String, serde_json::Value>,
    ) -> Result<(String, Vec<(String, String)>)> {
        let mut remote_parts: Vec<String> = Vec::new();
        // 并行度：只导出五个非路径键，且用 `${K:-v}` 形式——远端 profile 已设的值优先。
        remote_parts.extend(crate::utils::perf_env::remote_export_statements(
            session_env,
            Self::shell_escape,
        ));
        let mut provider_env = provider_env.clone();
        // exec：让 CLI 进程替换掉这层 shell，命令行只在启动瞬间存在，会话期间不留在进程表里
        let mut remote_cli = "exec $SHELL -l".to_string();
        if let Some(adapter) = adapter {
            // 分层原生配置的 Codex `-c` 叶子是 SSH 唯一转发的启动选项，其余见 SSH_UNFORWARDED_OPTIONS
            let forwarded = adapter_options
                .iter()
                .filter(|(key, _)| *key == cc_cli_adapters::NATIVE_CODEX_CONFIG_OPTION)
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect();
            let input = LaunchArgsInput {
                provider,
                yolo_mode,
                ..LaunchArgsInput::new(
                    launch_args::LaunchRuntime::Ssh,
                    &ssh.remote_path,
                    &forwarded,
                )
            };
            let launch = launch_args::build_launch_args(adapter, session_id, &input)?;
            provider_env.extend(launch.env);
            remote_cli = format!("exec {}", adapter.info().executable);
            for arg in &launch.args {
                remote_cli.push(' ');
                remote_cli.push_str(&Self::shell_escape(arg));
            }
        }

        // Provider 环境变量注入（白名单 key 格式 + value 转义）
        let mut secret_env = Vec::new();
        if adapter.is_some() {
            let mut keys: Vec<&String> = provider_env.keys().collect();
            keys.sort();
            for k in keys {
                let v = &provider_env[k];
                if !Self::is_valid_env_key(k) {
                    warn!("Skipping env var with invalid key: {}", k);
                } else if secrets_out_of_band {
                    secret_env.push((k.clone(), v.clone()));
                } else {
                    remote_parts.push(format!("export {}={}", k, Self::shell_escape(v)));
                }
            }
        }

        // ~ 或 ~/ 表示 home 目录，SSH 登录默认就在 home，跳过 cd
        if ssh.remote_path != "~" && ssh.remote_path != "~/" {
            let target = cc_panes_paths::posix_cd_target(&ssh.remote_path);
            remote_parts.push(format!("cd {target}"));
        }
        remote_parts.push(remote_cli);
        Ok((remote_parts.join(" && "), secret_env))
    }

    /// 兼容旧 SSH 配置的系统 OpenSSH 回退命令。
    pub(super) fn build_ssh_command(
        &self,
        ssh: &SshConnectionInfo,
        remote_command: &str,
    ) -> Result<(String, Vec<String>)> {
        let ssh_path = cached_which("ssh").map_err(|_| anyhow!("ssh not found in PATH"))?;

        let mut args = vec!["-tt".to_string()];
        append_ssh_session_options(&mut args);
        if ssh.port != 22 {
            args.extend(["-p".to_string(), ssh.port.to_string()]);
        }
        if let Some(ref id) = ssh.identity_file {
            args.extend(["-i".to_string(), id.clone()]);
        }

        let target = match &ssh.user {
            Some(user) => format!("{}@{}", user, ssh.host),
            None => ssh.host.clone(),
        };
        args.push(target);
        args.push(remote_command.to_string());

        Ok((ssh_path.to_string_lossy().into_owned(), args))
    }
}
