//! 会话进程的环境变量。

use super::*;

fn perf_env_runtime(runtime: LaunchRuntime) -> crate::utils::PerfEnvRuntime {
    match runtime {
        LaunchRuntime::Ssh => crate::utils::PerfEnvRuntime::Ssh,
        LaunchRuntime::Wsl => crate::utils::PerfEnvRuntime::Wsl,
        LaunchRuntime::Local => crate::utils::PerfEnvRuntime::Local,
    }
}

/// WSL 透传：把 CC_PANES_* env 通过 WSLENV 暴露给 WSL 子进程
/// （Windows env 默认不进 WSL，必须列出 key；纯字符串用裸 key 即可，无需 /p。
/// 例外是 CC_PANES_CTL —— 它是**路径**，必须带 /p 才会被翻成 /mnt/... 形式）
pub(super) fn export_env_to_wsl(
    env_vars: &mut HashMap<String, String>,
    perf_env_applied_keys: &[String],
) {
    let mut wsl_keys: Vec<&str> = vec![
        "CC_PANES_CLI_TOOL",
        "CC_PANES_PROJECT_PATH",
        "CC_PANES_PTY_SESSION_ID",
        "CC_PANES_RUNTIME_KIND",
        "CC_PANES_WORKSPACE_NAME",
    ];
    if env_vars.contains_key("CC_PANES_WORKSPACE_PATH") {
        wsl_keys.push("CC_PANES_WORKSPACE_PATH");
    }
    if env_vars.contains_key("CC_PANES_PLANS_DIR") {
        wsl_keys.push("CC_PANES_PLANS_DIR/p");
    }
    if env_vars.contains_key("CC_PANES_API_TOKEN") {
        wsl_keys.extend([
            "CC_PANES_API_BASE_URL",
            "CC_PANES_API_PORT",
            "CC_PANES_API_TOKEN",
        ]);
    }
    if env_vars.contains_key("CC_PANES_LAUNCH_ID") {
        wsl_keys.push("CC_PANES_LAUNCH_ID");
    }
    if env_vars.contains_key("CC_PANES_TASK_BINDING_ID") {
        wsl_keys.push("CC_PANES_TASK_BINDING_ID");
    }
    if env_vars.contains_key("CC_PANES_DISPATCH_TASK_ID") {
        wsl_keys.push("CC_PANES_DISPATCH_TASK_ID");
    }
    if env_vars.contains_key("CC_PANES_WORKSPACE_SNAPSHOT_ID") {
        wsl_keys.push("CC_PANES_WORKSPACE_SNAPSHOT_ID");
    }
    if env_vars.contains_key(super::super::ctl_sidecar::SESSION_CTL_ENV_KEY) {
        // /p = 路径翻译。WSL 内敲 `"$CC_PANES_CTL" status` 即可（走 interop
        // 跑 Windows 那份 exe，它的 127.0.0.1 正好是服务在听的那个）。
        wsl_keys.push("CC_PANES_CTL/p");
    }
    if env_vars.contains_key("CC_PANES_RUN") {
        wsl_keys.push("CC_PANES_RUN/p");
    }
    let mut wsl_entries = wsl_keys
        .iter()
        .map(|key| key.to_string())
        .collect::<Vec<_>>();
    // 并行度键：纯数值裸 key；RIPGREP_CONFIG_PATH 是宿主路径，/p 让 WSL 翻成 /mnt/...
    wsl_entries.extend(crate::utils::perf_env::wslenv_entries(
        perf_env_applied_keys,
    ));
    let injected = wsl_entries.join(":");
    let merged = match env_vars.get("WSLENV") {
        Some(existing) if !existing.is_empty() => {
            format!("{}:{}", existing, injected)
        }
        _ => injected,
    };
    env_vars.insert("WSLENV".to_string(), merged);
}

impl TerminalService {
    /// 颜色、locale 与并行度环境，返回实际写入的并行度键。
    pub(super) fn apply_terminal_env(
        &self,
        scope: &LaunchScope<'_>,
        performance_settings: &crate::models::performance_settings::PerformanceSettings,
        env_vars: &mut HashMap<String, String>,
    ) -> Vec<String> {
        // 注入终端环境变量（macOS Release .app 从 Finder 启动时不继承终端环境）
        crate::utils::ensure_cli_color_env(env_vars);
        // GUI 应用不继承 shell locale（macOS 从 Finder/Dock 启动即如此），不补的话
        // 整条会话跑在 LC_CTYPE=C 下，多字节文本的字符数与显示宽度都会算错。
        // 已经是 UTF-8 则不动——判据与 WSL Codex 那条路径一致。
        crate::utils::ensure_utf8_locale(env_vars);
        // 并行度环境（docs/107 P2）：CARGO_BUILD_JOBS / MAKEFLAGS / … / RIPGREP_CONFIG_PATH。
        // 用户进程环境或启动档里已有的键不覆盖；SSH 不带路径键（远端没有 rgrc）。
        // 实际写入的键记下来，WSL 分支据此追加 WSLENV 条目。
        let perf_env_runtime = perf_env_runtime(scope.runtime);
        let perf_env_plan = crate::utils::build_perf_env(
            performance_settings,
            crate::models::performance_settings::logical_cores(),
            self.app_paths.data_dir(),
            perf_env_runtime,
        );
        crate::utils::apply_perf_env(env_vars, &perf_env_plan)
    }

    /// 写入 CC_PANES_* 变量，返回这次会话可用的 Orchestrator 信息。
    pub(super) fn apply_session_env(
        &self,
        scope: &LaunchScope<'_>,
        session_id: &str,
        workspace_snapshot_id: Option<&str>,
        profile_skill_prompt: Option<&str>,
        sidecar_resource_dir: Option<&Path>,
        env_vars: &mut HashMap<String, String>,
    ) -> Option<OrchestratorInfo> {
        let LaunchScope {
            launch_id,
            project_path,
            workspace_name,
            cli_tool,
            runtime_kind,
            ssh,
            wsl,
            resolved_workspace,
            ..
        } = *scope;
        env_vars.insert(
            "CC_PANES_PTY_SESSION_ID".to_string(),
            session_id.to_string(),
        );
        if let Some(workspace_snapshot_id) = workspace_snapshot_id {
            env_vars.insert(
                "CC_PANES_WORKSPACE_SNAPSHOT_ID".to_string(),
                workspace_snapshot_id.to_string(),
            );
        }
        if let Some(launch_id) = launch_id {
            env_vars.insert("CC_PANES_LAUNCH_ID".to_string(), launch_id.to_string());
        }
        env_vars.insert(
            "CC_PANES_CLI_TOOL".to_string(),
            cli_tool.as_id().to_string(),
        );
        env_vars.insert(
            "CC_PANES_RUNTIME_KIND".to_string(),
            runtime_kind.to_string(),
        );
        if let Some(prompt) = profile_skill_prompt {
            env_vars.insert(
                "CC_PANES_LAUNCH_PROFILE_SKILLS".to_string(),
                prompt.to_string(),
            );
        }
        if let Some(wsl) = wsl {
            if let Some(distro) = wsl
                .distro
                .as_deref()
                .filter(|value| !value.trim().is_empty())
            {
                env_vars.insert("CC_PANES_WSL_DISTRO".to_string(), distro.to_string());
            }
        }

        // 让会话内的人与 AI 直接够得到 cc-panes-ctl（orchestrator 死时仍可经 daemon
        // 接管会话）。只写这一个绝对路径变量，**不碰 PATH**——原因见
        // ctl_sidecar::session_ctl_env_value 的文档注释。
        if let Some(ctl_path) =
            super::super::ctl_sidecar::session_ctl_env_value(sidecar_resource_dir, ssh.is_some())
        {
            env_vars.insert(
                super::super::ctl_sidecar::SESSION_CTL_ENV_KEY.to_string(),
                ctl_path,
            );
        }

        if wsl.is_some() {
            match super::super::ctl_sidecar::materialize_wsl_runner(self.app_paths.data_dir()) {
                Ok(path) => {
                    env_vars.insert("CC_PANES_RUN".into(), path.to_string_lossy().into_owned());
                }
                Err(error) => warn!(%error, "failed to materialize native WSL heavy runner"),
            }
        }

        // 数据目录下发（SSH 不下发；WSL 进 WSLENV 带 /p）。
        apply_session_data_dir_env(
            env_vars,
            self.app_paths.data_dir(),
            perf_env_runtime(scope.runtime),
        );

        env_vars.insert(
            "CC_PANES_PROJECT_PATH".to_string(),
            project_path.to_string(),
        );
        let canonical_workspace_name = resolved_workspace
            .as_ref()
            .map(|w| w.name.as_str())
            .or(workspace_name);
        if let Some(name) = canonical_workspace_name {
            if !name.trim().is_empty() {
                env_vars.insert("CC_PANES_WORKSPACE_NAME".to_string(), name.to_string());
                // plan 归档落工作空间层（docs/98 第三批）。SSH 远端看不到本机数据目录，不下发；
                // WSL 经 WSLENV `/p` 翻成 /mnt/... 路径。
                if ssh.is_none() {
                    env_vars.insert(
                        "CC_PANES_PLANS_DIR".to_string(),
                        self.app_paths
                            .workspace_plans_dir(name)
                            .to_string_lossy()
                            .into_owned(),
                    );
                }
            }
        }
        // workspace 根路径（用于 plan-as-memory 钩子的分级归档）。默认工作空间的 path 就是
        // 数据目录——不暴露给 hook，否则 plan 归档会写进 ~/.cc-panes/.ccpanes/（docs/98）。
        if let Some(ws_path) = resolved_workspace
            .as_ref()
            .and_then(|w| w.path.as_deref())
            .filter(|p| !p.trim().is_empty())
            .filter(|p| !Path::new(p).starts_with(self.app_paths.data_dir()))
        {
            env_vars.insert("CC_PANES_WORKSPACE_PATH".to_string(), ws_path.to_string());
        }

        let orchestrator_info_for_launch = if ssh.is_some() {
            None
        } else {
            self.healthy_orchestrator_info()
        };

        // 注入 Orchestrator API 信息到所有 PTY 会话（仅本地模式）
        if let Some(info) = orchestrator_info_for_launch.as_ref() {
            env_vars.insert("CC_PANES_API_PORT".to_string(), info.port.to_string());
            env_vars.insert("CC_PANES_API_TOKEN".to_string(), info.token.clone());
            env_vars.insert(
                "CC_PANES_API_BASE_URL".to_string(),
                format!("http://127.0.0.1:{}", info.port),
            );
        }
        orchestrator_info_for_launch
    }
}
