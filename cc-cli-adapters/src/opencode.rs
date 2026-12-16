//! OpenCode CLI 适配器

use crate::atomic_file::{write_atomic, write_atomic_if_absent};
use crate::descriptor::{
    AcpDescriptor, AcpProgram, CliDescriptor, EndpointPreference, InstallDescriptor, InstallMethod,
    ProviderEnvDescriptor, WslInstall, ANY_OS, GEMINI_API_BASE, SCRIPT, UNIX, WINDOWS,
};
use crate::launch_args::{
    build_launch_args, push_flag, LaunchArgs, LaunchArgsInput, LaunchOption, LaunchRuntime,
};
use crate::{
    CliAdapterContext, CliCommandResult, CliToolAdapter, CliToolCapabilities, CliToolInfo,
    ProjectHookDefinition, ProjectHookStatus,
};
use anyhow::{anyhow, Result};
use std::collections::HashMap;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::Duration;
use tracing::{info, warn};

/// CC-Panes opencode 插件源码（随 crate 编译进二进制），由 `sync_project_hooks`
/// 写入项目 `.opencode/plugins/ccpanes.js`，实现 worker→leader 自动回报。
const CCPANES_PLUGIN_JS: &str = include_str!("../assets/opencode/ccpanes-plugin.js");

/// OpenCode 自定义主题必须包含完整颜色表；它不会把 partial theme 与内置主题合并。
/// 此资产固化 OpenCode 1.18.4 内置主题的 dark 值，并让根、面板与控件背景透明。
const CCPANES_THEME_JSON: &str = include_str!("../assets/opencode/ccpanes-theme.json");
const CCPANES_THEME_NAME: &str = "ccpanes";

/// 唯一的项目级 hook 名（opencode 用单个插件覆盖全部生命周期事件）。
const OPENCODE_PLUGIN_HOOK: &str = "ccpanes-plugin";
const CONFIG_WRITE_DEADLINE: Duration = Duration::from_secs(5);

/// 静态知识（docs/124 descriptor 组）。
pub(crate) const DESCRIPTOR: CliDescriptor = CliDescriptor {
    id: "opencode",
    display_name: "OpenCode",
    product_name: "OpenCode",
    short_name: "OpenCode",
    executable: "opencode",
    always_auto_approves: false,
    home: None,
    install: InstallDescriptor {
        homepage: Some("https://opencode.ai/docs/"),
        methods: &[
            InstallMethod::new(SCRIPT, "curl -fsSL https://opencode.ai/install | bash", UNIX, Some("curl")),
            InstallMethod::new("Homebrew", "brew install anomalyco/tap/opencode", UNIX, Some("brew")),
            InstallMethod::new("Scoop", "scoop install opencode", WINDOWS, Some("scoop")),
            InstallMethod::new("npm", "npm install -g opencode-ai", ANY_OS, Some("npm")),
        ],
        npm_package: Some("opencode-ai"),
        pypi_package: None,
        self_update: Some("opencode upgrade"),
        wsl: Some(WslInstall::Npm),
        missing_hint: Some("Install OpenCode with: npm install -g opencode-ai --registry=https://registry.npmjs.org"),
    },
    provider_env: ProviderEnvDescriptor {
        conflict_vars: &[
            "OPENAI_API_KEY",
            "OPENAI_BASE_URL",
            "ANTHROPIC_API_KEY",
            "ANTHROPIC_BASE_URL",
            "OPENCODE_CONFIG",
        ],
        telemetry_opt_out: &[],
        endpoint: EndpointPreference::ProviderPrimary,
        gemini_base_url_var: GEMINI_API_BASE,
    },
    acp: Some(AcpDescriptor {
        label: "OpenCode",
        program: AcpProgram::Native,
        args: &["acp"],
        requirement: "OpenCode CLI (native ACP)",
        env: &[],
        registry_id: Some("opencode"),
    }),
};

pub struct OpenCodeAdapter {
    info: CliToolInfo,
    caps: CliToolCapabilities,
}

impl OpenCodeAdapter {
    pub fn new() -> Self {
        Self {
            info: DESCRIPTOR.tool_info(),
            caps: CliToolCapabilities {
                supports_provider: true,
                supports_resume: true,
                supports_mcp: true,
                supports_system_prompt: true,
                supports_workspace: false,
                supports_project_hooks: true,
                supports_issued_session_id: false,
                supports_rpc: false,
                supports_structured_result: false,
                // YOLO 经会话配置 `permission: "allow"` 注入（见 build_command）
                supports_yolo: true,
                supports_orchestrated_launch: true,
                // build_command 不消费任何 per-launch 参数键
                supports_effort_option: false,
                supports_verbose_option: false,
                supports_max_turns_option: false,
                compatible_provider_types: vec![
                    "open_ai".into(),
                    "opencode".into(),
                    "anthropic".into(),
                ],
            },
        }
    }

    fn qualified_model_id(
        provider: Option<&crate::CliProvider>,
        model_id: Option<&str>,
    ) -> Option<String> {
        let model_id = model_id?;
        if model_id.contains('/') {
            return Some(model_id.to_string());
        }

        let provider_key = match provider?.provider_type.as_str() {
            "open_ai" => "openai",
            "anthropic" => "anthropic",
            "opencode" => "opencode",
            _ => return Some(model_id.to_string()),
        };
        Some(format!("{provider_key}/{model_id}"))
    }

    fn adapter_root(ctx: &CliAdapterContext) -> PathBuf {
        ctx.data_dir
            .join("cli-adapters/opencode")
            .join(&ctx.session_id)
    }

    /// 生成 per-session 的 opencode.json，注入 orchestrator MCP、系统 prompt
    /// (instructions) 与 provider 凭证，返回配置文件路径（经 `OPENCODE_CONFIG` 注入）。
    ///
    /// 没有任何可注入内容时返回 `Ok(None)`，调用方则不设置 `OPENCODE_CONFIG`。
    fn write_session_config(
        &self,
        ctx: &CliAdapterContext,
        theme: Option<&serde_json::Value>,
    ) -> Result<Option<String>> {
        let mut config = serde_json::Map::new();
        config.insert(
            "$schema".to_string(),
            serde_json::Value::String("https://opencode.ai/config.json".to_string()),
        );
        let mut has_content = false;

        let adapter_root = Self::adapter_root(ctx);

        for path in [
            adapter_root.join("tui.json"),
            adapter_root.join("opencode.json.tui-migration.bak"),
        ] {
            if path.is_file() {
                std::fs::remove_file(path)?;
            }
        }

        if let Some(theme) = theme {
            config.insert("theme".to_string(), theme.clone());
            has_content = true;
        }

        // OpenCode has no Claude-compatible CLI permission flag. Mirror the
        // shared YOLO profile setting through its native session config.
        if ctx.yolo_mode {
            config.insert(
                "permission".to_string(),
                serde_json::Value::String("allow".to_string()),
            );
            has_content = true;
        }

        // ---- MCP 注入（orchestrator + 共享 MCP）----
        if !ctx.skip_mcp {
            let mut mcp = serde_json::Map::new();

            if let (true, Some(port), Some(token)) = (
                ctx.wants_ccpanes_mcp(),
                ctx.orchestrator_port,
                ctx.orchestrator_token.as_ref(),
            ) {
                // token 同时经 URL query 与 Authorization header 传递；launchId
                // 让 orchestrator 在 launch_task 时识别 caller。对齐 claude.rs。
                let mut url = format!("http://127.0.0.1:{}/mcp?token={}", port, token);
                if let Some(launch_id) = ctx.launch_id.as_deref() {
                    url.push_str("&launchId=");
                    url.push_str(launch_id);
                }
                mcp.insert(
                    "ccpanes".to_string(),
                    serde_json::json!({
                        "type": "remote",
                        "url": url,
                        "enabled": true,
                        "headers": { "Authorization": format!("Bearer {}", token) }
                    }),
                );
            }

            // 工作空间层 + 项目覆盖层（docs/110 批 2）：stdio → `local`（command 数组 + environment），
            // HTTP → `remote`；SSE 不在 opencode 的远程 schema 里（Streamable HTTP），跳过。
            // 优先级低于共享 MCP 与 ccpanes，与 claude.rs 的合并顺序一致。
            for (name, value) in ctx.allowed_workspace_mcp_servers() {
                if name == "ccpanes" {
                    continue;
                }
                if let Some(entry) = opencode_layer_entry(value) {
                    mcp.insert(name.clone(), entry);
                }
            }

            for (name, url) in &ctx.shared_mcp_urls {
                let mut entry = serde_json::json!({
                    "type": "remote",
                    "url": url,
                    "enabled": true
                });
                // 远程共享 MCP 的请求头（opencode.ai/docs/mcp-servers：remote 的 `headers`）
                if let Some(remote) = ctx
                    .shared_mcp_remote
                    .get(name)
                    .filter(|remote| !remote.headers.is_empty())
                {
                    entry["headers"] = serde_json::json!(remote.headers);
                }
                mcp.insert(name.clone(), entry);
            }

            if !mcp.is_empty() {
                config.insert("mcp".to_string(), serde_json::Value::Object(mcp));
                has_content = true;
            }
        }

        // ---- 技能挂载（docs/110 批 1）----
        // `skills.paths`：额外的技能目录（opencode.ai/docs/skills；1.17 只认对象形态，新版
        // schema 仍接受它，数组形态在 1.17 会被拒绝——实机 1.17.11 验证，见 docs/110 §7）。
        let skill_roots = crate::skill_mounts::mount_skill_roots(&ctx.skill_mount_paths);
        if !skill_roots.is_empty() {
            let paths: Vec<String> = skill_roots
                .iter()
                .map(|root| root.to_string_lossy().into_owned())
                .collect();
            config.insert("skills".to_string(), serde_json::json!({ "paths": paths }));
            has_content = true;
        }

        // ---- 系统 prompt（写入 instructions 文件并引用）----
        if let Some(prompt) = ctx
            .append_system_prompt
            .as_deref()
            .map(str::trim)
            .filter(|p| !p.is_empty())
        {
            std::fs::create_dir_all(&adapter_root)?;
            let instructions_path = adapter_root.join("instructions.md");
            write_atomic(&instructions_path, prompt.as_bytes())?;
            config.insert(
                "instructions".to_string(),
                serde_json::json!([instructions_path.to_string_lossy()]),
            );
            has_content = true;
        }

        // ---- provider 凭证（best-effort：写 options.apiKey/baseURL）----
        // CC-Panes 的 provider 不携带 model，故只注入凭证、不强设默认 model；
        // 模型选择交给 opencode 自身状态。config_profile 不含凭证，跳过。
        if let Some(provider) = ctx.provider.as_ref() {
            if let Some(provider_id) = match provider.provider_type.as_str() {
                "open_ai" => Some("openai"),
                "anthropic" => Some("anthropic"),
                "opencode" => Some("opencode"),
                _ => None,
            } {
                if provider.api_key.is_some() || provider.base_url.is_some() {
                    let mut options = serde_json::Map::new();
                    if let Some(api_key) = provider.api_key.as_ref() {
                        options.insert(
                            "apiKey".to_string(),
                            serde_json::Value::String(api_key.clone()),
                        );
                    }
                    if let Some(base_url) = provider.base_url.as_ref() {
                        options.insert(
                            "baseURL".to_string(),
                            serde_json::Value::String(base_url.clone()),
                        );
                    }
                    config.insert(
                        "provider".to_string(),
                        serde_json::json!({ provider_id: { "options": options } }),
                    );
                    has_content = true;
                }
            }
        }

        if !has_content {
            return Ok(None);
        }

        std::fs::create_dir_all(&adapter_root)?;
        let config_path = adapter_root.join("opencode.json");
        write_atomic(
            &config_path,
            serde_json::to_vec_pretty(&serde_json::Value::Object(config))?,
        )?;
        Ok(Some(config_path.to_string_lossy().into_owned()))
    }

    /// WSL 会话的每会话配置（docs/110 批 4）：MCP、`instructions`（提示词回退）与 Provider 都写进
    /// 同一份文件，路径仍是宿主路径，由调用方换成 `/mnt/...` 后经 `OPENCODE_CONFIG` 交给 guest。
    /// 不写主题（guest 的 TUI 配置不归我们管）；没有任何内容时返回 None。
    pub fn write_wsl_session_config(&self, ctx: &CliAdapterContext) -> Result<Option<String>> {
        self.write_session_config(ctx, None)
    }

    fn default_user_config_path(file_name: &str) -> Option<PathBuf> {
        let config_root = std::env::var_os("XDG_CONFIG_HOME")
            .filter(|path| !path.is_empty())
            .map(PathBuf::from)
            .or_else(|| dirs::home_dir().map(|home| home.join(".config")))?;
        Some(config_root.join("opencode").join(file_name))
    }

    fn read_user_config(
        path: Option<&Path>,
        kind: &str,
    ) -> std::result::Result<Option<serde_json::Map<String, serde_json::Value>>, ()> {
        let Some(path) = path.filter(|path| path.is_file()) else {
            return Ok(None);
        };
        let bytes = std::fs::read(path).map_err(|error| {
            warn!(
                path = %path.display(),
                %error,
                "opencode: unable to read user {kind} config; skipping session theme"
            );
        })?;
        match serde_json::from_slice(&bytes) {
            Ok(serde_json::Value::Object(config)) => Ok(Some(config)),
            Ok(_) => {
                warn!(
                    path = %path.display(),
                    "opencode: user {kind} config is not an object; skipping session theme"
                );
                Err(())
            }
            Err(error) => {
                warn!(
                    path = %path.display(),
                    %error,
                    "opencode: invalid user {kind} config; skipping session theme"
                );
                Err(())
            }
        }
    }

    /// 隔离（docs/110 批 3）：把 OpenCode 自己会加载、但启动档没选中的 server 写成
    /// `enabled:false`，经 `OPENCODE_CONFIG_CONTENT` 注入（见 `opencode_isolation`）。
    fn mcp_isolation_content(ctx: &CliAdapterContext) -> Option<String> {
        if !ctx.disable_unlisted_mcp_servers {
            return None;
        }
        let injected = Self::injected_mcp_names(ctx);
        let existing = std::env::var(crate::opencode_isolation::CONTENT_ENV).ok();
        crate::opencode_isolation::isolation_content(
            ctx,
            Self::launch_root(ctx),
            &injected,
            existing.as_deref(),
        )
    }

    /// 本次写进每会话配置的 server 名（与 `write_session_config` 的 MCP 段同口径）。
    fn injected_mcp_names(ctx: &CliAdapterContext) -> std::collections::BTreeSet<String> {
        let mut names = std::collections::BTreeSet::new();
        if ctx.skip_mcp {
            return names;
        }
        if ctx.wants_ccpanes_mcp()
            && ctx.orchestrator_port.is_some()
            && ctx.orchestrator_token.is_some()
        {
            names.insert("ccpanes".to_string());
        }
        names.extend(ctx.shared_mcp_urls.keys().cloned());
        names.extend(
            ctx.allowed_workspace_mcp_servers()
                .filter(|(name, value)| *name != "ccpanes" && opencode_layer_entry(value).is_some())
                .map(|(name, _)| name.clone()),
        );
        names
    }

    fn launch_root(ctx: &CliAdapterContext) -> &Path {
        Path::new(
            ctx.workspace_path
                .as_deref()
                .unwrap_or(ctx.project_path.as_str()),
        )
    }

    fn project_theme_path(ctx: &CliAdapterContext) -> PathBuf {
        Self::launch_root(ctx)
            .join(".opencode")
            .join("themes")
            .join(format!("{CCPANES_THEME_NAME}.json"))
    }

    fn read_project_theme(
        ctx: &CliAdapterContext,
    ) -> std::result::Result<Option<serde_json::Value>, ()> {
        let project = Self::launch_root(ctx);
        let project_config = project.join(".opencode");
        let candidates = [
            project.join("opencode.json"),
            project.join("opencode.jsonc"),
            project_config.join("opencode.json"),
            project_config.join("opencode.jsonc"),
            project.join("tui.json"),
            project.join("tui.jsonc"),
            project_config.join("tui.json"),
            project_config.join("tui.jsonc"),
        ];
        let mut theme = None;

        for path in candidates {
            let Some(config) = Self::read_user_config(Some(&path), "project")? else {
                continue;
            };
            if let Some(value) = config.get("theme") {
                if !value.is_string() {
                    warn!(
                        path = %path.display(),
                        "opencode: project theme is not a string; skipping session theme"
                    );
                    return Err(());
                }
                theme = Some(value.clone());
            }
        }

        Ok(theme)
    }

    fn project_theme_matches(path: &Path) -> bool {
        std::fs::read(path)
            .map(|content| content == CCPANES_THEME_JSON.as_bytes())
            .unwrap_or(false)
    }

    fn project_theme_is_legacy_ccpanes(path: &Path) -> bool {
        let Ok(content) = std::fs::read(path) else {
            return false;
        };
        let Ok(actual) = serde_json::from_slice::<serde_json::Value>(&content) else {
            return false;
        };
        let Ok(mut legacy) = serde_json::from_str::<serde_json::Value>(CCPANES_THEME_JSON) else {
            return false;
        };
        let Some(theme) = legacy
            .get_mut("theme")
            .and_then(serde_json::Value::as_object_mut)
        else {
            return false;
        };
        for key in ["background", "backgroundPanel", "backgroundElement"] {
            theme.insert(
                key.to_string(),
                serde_json::Value::String("none".to_string()),
            );
        }
        actual == legacy
    }

    fn ensure_project_theme(ctx: &CliAdapterContext, user_theme_path: Option<&Path>) -> bool {
        if let Some(path) = user_theme_path.filter(|path| path.exists()) {
            warn!(
                path = %path.display(),
                "opencode: global ccpanes theme is user-owned; skipping session theme"
            );
            return false;
        }

        let path = Self::project_theme_path(ctx);
        if path.exists() {
            if Self::project_theme_matches(&path) {
                return true;
            }
            if Self::project_theme_is_legacy_ccpanes(&path) {
                if let Err(error) = write_atomic(&path, CCPANES_THEME_JSON.as_bytes()) {
                    warn!(
                        path = %path.display(),
                        %error,
                        "opencode: unable to migrate legacy ccpanes theme"
                    );
                    return false;
                }
                return true;
            }
            warn!(
                path = %path.display(),
                "opencode: ccpanes theme path is already user-owned; skipping session theme"
            );
            return false;
        }

        let Some(parent) = path.parent() else {
            return false;
        };
        if let Err(error) = std::fs::create_dir_all(parent) {
            warn!(
                path = %parent.display(),
                %error,
                "opencode: unable to create project theme directory; skipping session theme"
            );
            return false;
        }

        match write_atomic_if_absent(&path, CCPANES_THEME_JSON.as_bytes()) {
            Ok(true) => true,
            Ok(false) => Self::project_theme_matches(&path),
            Err(error) => {
                warn!(
                    path = %path.display(),
                    %error,
                    "opencode: unable to create project theme; skipping session theme"
                );
                false
            }
        }
    }

    fn write_session_tui_config(
        &self,
        ctx: &CliAdapterContext,
        custom_tui_config: Option<&OsStr>,
        user_tui_config: Option<&Path>,
        user_main_config: Option<&Path>,
        user_theme_path: Option<&Path>,
    ) -> Result<Option<String>> {
        if custom_tui_config.is_some() {
            return Ok(None);
        }

        let mut config = match Self::read_user_config(user_tui_config, "tui") {
            Ok(Some(config)) => config,
            Ok(None) => serde_json::Map::new(),
            Err(()) => return Ok(None),
        };

        if config.get("theme").is_some_and(|theme| !theme.is_string()) {
            warn!("opencode: user tui theme is not a string; skipping session theme");
            return Ok(None);
        }

        if !config.contains_key("theme") {
            let legacy = match Self::read_user_config(user_main_config, "main") {
                Ok(config) => config,
                Err(()) => return Ok(None),
            };
            if let Some(theme) = legacy.and_then(|config| config.get("theme").cloned()) {
                if !theme.is_string() {
                    warn!("opencode: user main theme is not a string; skipping session theme");
                    return Ok(None);
                }
                config.insert("theme".to_string(), theme);
            }
        }

        let project_theme = match Self::read_project_theme(ctx) {
            Ok(theme) => theme,
            Err(()) => return Ok(None),
        };
        if let Some(theme) = project_theme {
            config.insert("theme".to_string(), theme);
        }

        if !config.contains_key("theme") {
            if !Self::ensure_project_theme(ctx, user_theme_path) {
                return Ok(None);
            }
            config.insert("theme".to_string(), serde_json::json!(CCPANES_THEME_NAME));
        }

        config
            .entry("$schema".to_string())
            .or_insert_with(|| serde_json::json!("https://opencode.ai/tui.json"));

        let adapter_root = Self::adapter_root(ctx);
        std::fs::create_dir_all(&adapter_root)?;
        // OpenCode 1.4 migrates legacy theme next to opencode.json as tui.json.
        // Keep the explicit TUI config on a distinct path so both channels work.
        let config_path = adapter_root.join("ccpanes-tui.json");
        write_atomic(
            &config_path,
            serde_json::to_vec_pretty(&serde_json::Value::Object(config))?,
        )?;
        Ok(Some(config_path.to_string_lossy().into_owned()))
    }

    fn write_session_configs(
        &self,
        ctx: &CliAdapterContext,
        custom_tui_config: Option<&OsStr>,
        user_tui_config: Option<&Path>,
        user_main_config: Option<&Path>,
        user_theme_path: Option<&Path>,
    ) -> Result<HashMap<String, String>> {
        let mut env_inject = HashMap::new();
        let tui_config_path = self.write_session_tui_config(
            ctx,
            custom_tui_config,
            user_tui_config,
            user_main_config,
            user_theme_path,
        )?;
        let session_theme = tui_config_path.as_deref().and_then(|path| {
            let bytes = std::fs::read(path).ok()?;
            let config: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
            config.get("theme").cloned()
        });
        if let Some(config_path) = self.write_session_config(ctx, session_theme.as_ref())? {
            env_inject.insert("OPENCODE_CONFIG".to_string(), config_path);
        }
        if let Some(content) = Self::mcp_isolation_content(ctx) {
            env_inject.insert(crate::opencode_isolation::CONTENT_ENV.to_string(), content);
        }
        if let Some(config_path) = tui_config_path {
            env_inject.insert("OPENCODE_TUI_CONFIG".to_string(), config_path);
        }
        Ok(env_inject)
    }

    fn write_session_configs_bounded(
        &self,
        ctx: &CliAdapterContext,
        custom_tui_config: Option<&OsStr>,
        user_tui_config: Option<&Path>,
        user_main_config: Option<&Path>,
        user_theme_path: Option<&Path>,
    ) -> Result<HashMap<String, String>> {
        let context = ctx.clone();
        let custom_tui_config = custom_tui_config.map(std::ffi::OsStr::to_os_string);
        let user_tui_config = user_tui_config.map(Path::to_path_buf);
        let user_main_config = user_main_config.map(Path::to_path_buf);
        let user_theme_path = user_theme_path.map(Path::to_path_buf);
        let (result_tx, result_rx) = mpsc::sync_channel(1);
        let cancelled = Arc::new(AtomicBool::new(false));
        let worker_cancelled = Arc::clone(&cancelled);
        let adapter_root = Self::adapter_root(ctx);
        if let Err(error) = std::thread::Builder::new()
            .name("ccpanes-opencode-config".to_string())
            .spawn(move || {
                let adapter = OpenCodeAdapter::new();
                let result = adapter.write_session_configs(
                    &context,
                    custom_tui_config.as_deref(),
                    user_tui_config.as_deref(),
                    user_main_config.as_deref(),
                    user_theme_path.as_deref(),
                );
                if worker_cancelled.load(Ordering::Acquire) {
                    let _ = std::fs::remove_dir_all(adapter_root);
                    return;
                }
                let _ = result_tx.send(result);
            })
        {
            if ctx.provider.is_some() {
                return Err(anyhow!(
                    "Managed OpenCode session configuration worker could not start: {error}"
                ));
            }
            warn!(
                session_id = %ctx.session_id,
                %error,
                "opencode: config worker could not start; launching with native config"
            );
            return Ok(HashMap::new());
        }

        match result_rx.recv_timeout(CONFIG_WRITE_DEADLINE) {
            Ok(Ok(env)) => Ok(env),
            Ok(Err(error)) => {
                if ctx.provider.is_some() {
                    return Err(anyhow!(
                        "Managed OpenCode session configuration could not be written: {error}"
                    ));
                }
                warn!(
                    session_id = %ctx.session_id,
                    %error,
                    "opencode: session config write failed; launching with native config"
                );
                Ok(HashMap::new())
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                cancelled.store(true, Ordering::Release);
                if ctx.provider.is_some() {
                    return Err(anyhow!(
                        "Managed OpenCode session configuration timed out after {}ms",
                        CONFIG_WRITE_DEADLINE.as_millis()
                    ));
                }
                warn!(
                    session_id = %ctx.session_id,
                    timeout_ms = CONFIG_WRITE_DEADLINE.as_millis() as u64,
                    "opencode: session config write timed out; launching with native config"
                );
                Ok(HashMap::new())
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                if ctx.provider.is_some() {
                    return Err(anyhow!(
                        "Managed OpenCode session configuration worker stopped"
                    ));
                }
                warn!(
                    session_id = %ctx.session_id,
                    "opencode: session config worker stopped; launching with native config"
                );
                Ok(HashMap::new())
            }
        }
    }

    fn build_command_with_config_sources(
        &self,
        ctx: &CliAdapterContext,
        custom_tui_config: Option<&OsStr>,
        user_tui_config: Option<&Path>,
        user_main_config: Option<&Path>,
        user_theme_path: Option<&Path>,
    ) -> Result<CliCommandResult> {
        let env_inject = self.write_session_configs_bounded(
            ctx,
            custom_tui_config,
            user_tui_config,
            user_main_config,
            user_theme_path,
        )?;
        // Wallpaper transparency is handled by the terminal renderer; keep
        // OpenCode's native full TUI and alternate-screen behavior.
        let args = build_launch_args(self, &ctx.session_id, &LaunchArgsInput::local(ctx))?.args;
        let (command, args) = ctx.resolve_launch(&self.info.executable, args)?;
        info!(
            session_id = %ctx.session_id,
            command = %command,
            "opencode: building command"
        );
        Ok(CliCommandResult {
            command,
            args,
            env_remove: vec![],
            env_inject,
        })
    }

    fn plugin_path(project_path: &Path) -> std::path::PathBuf {
        project_path
            .join(".opencode")
            .join("plugins")
            .join("ccpanes.js")
    }
}

/// Claude 形状的层条目 → opencode 旧形 `mcp.<name>`（1.17 只认这一形；新版 schema 仍收）。
fn opencode_layer_entry(value: &serde_json::Value) -> Option<serde_json::Value> {
    if let Some(command) = value.get("command").and_then(serde_json::Value::as_str) {
        let mut argv = vec![serde_json::Value::String(command.to_string())];
        if let Some(args) = value.get("args").and_then(serde_json::Value::as_array) {
            argv.extend(args.iter().filter(|arg| arg.is_string()).cloned());
        }
        let mut entry = serde_json::json!({ "type": "local", "command": argv, "enabled": true });
        if let Some(env) = value
            .get("env")
            .and_then(serde_json::Value::as_object)
            .filter(|env| !env.is_empty())
        {
            entry["environment"] = serde_json::Value::Object(env.clone());
        }
        return Some(entry);
    }
    let url = value.get("url").and_then(serde_json::Value::as_str)?;
    if value.get("type").and_then(serde_json::Value::as_str) == Some("sse") {
        return None;
    }
    let mut entry = serde_json::json!({ "type": "remote", "url": url, "enabled": true });
    if let Some(headers) = value.get("headers").filter(|headers| headers.is_object()) {
        entry["headers"] = headers.clone();
    }
    Some(entry)
}

impl Default for OpenCodeAdapter {
    fn default() -> Self {
        Self::new()
    }
}

/// `mcp.<name>`（1.x）与 `mcp.servers.<name>`（2.0，opencode.ai/docs/mcp-servers）两种形态都收。
/// 条目必须带 `type`：没有的是只写 `enabled` / `disabled` 的局部覆盖，不是一个 server。
fn parse_opencode_user_mcp(content: &str) -> Result<Vec<crate::discovery::UserMcpServer>, String> {
    let root = crate::discovery::parse_json(content)?;
    let is_server = |entry: &serde_json::Value| {
        matches!(
            entry.get("type").and_then(|kind| kind.as_str()),
            Some("local" | "remote")
        )
    };
    let Some(mcp) = root.get("mcp").and_then(|value| value.as_object()) else {
        return Ok(Vec::new());
    };
    let nested = mcp
        .get("servers")
        .filter(|entry| !is_server(entry))
        .and_then(|value| value.as_object());
    Ok(mcp
        .iter()
        .chain(nested.into_iter().flatten())
        .filter(|(_, entry)| is_server(entry))
        .map(|(name, entry)| {
            crate::discovery::parse_entry(name, entry, &crate::discovery::CLAUDE_SHAPE)
        })
        .collect())
}

impl CliToolAdapter for OpenCodeAdapter {
    fn descriptor(&self) -> &'static CliDescriptor {
        &DESCRIPTOR
    }

    fn info(&self) -> &CliToolInfo {
        &self.info
    }

    fn capabilities(&self) -> &CliToolCapabilities {
        &self.caps
    }

    /// `$XDG_CONFIG_HOME/opencode/skills`（默认 `~/.config/opencode/skills`；1.17.11
    /// `opencode debug skill` 实测）。
    fn user_skills_dir(&self) -> Option<PathBuf> {
        crate::discovery::xdg_config_dir("opencode").map(|dir| dir.join("skills"))
    }

    fn project_skill_roots(&self) -> &'static [&'static str] {
        &[".agents/skills", ".claude/skills", ".opencode/skills"]
    }

    /// 与 MCP 隔离用的是同一份用户级文件清单（[`crate::opencode_isolation`]）。
    fn user_mcp_config(&self, _data_dir: &Path) -> Option<crate::discovery::UserMcpConfig> {
        Some(crate::discovery::UserMcpConfig::new(
            crate::opencode_isolation::user_config_files(),
            parse_opencode_user_mcp,
        ))
    }

    /// docs/110 批 0：当前代码的真实注入面（不是目标形态），守卫见 tests/injection_profile_honesty.rs。
    /// - MCP：每会话 `OPENCODE_CONFIG`；共享 MCP 带请求头，含工作空间层（docs/110 批 2）；
    ///   隔离（批 3）：没选中的 server 经 `OPENCODE_CONFIG_CONTENT` 写成 `enabled:false`。
    /// - 技能：挂载目录写进同一份配置的 `skills.paths`；`instructions` 是提示词通道。
    /// - WSL（批 4）：同一个 adapter 生成每会话配置（`terminal_service/wsl_opencode.rs`），路径换成
    ///   `/mnt/...`。MCP 只进 HTTP 型（工作空间 stdio 是宿主命令；远程不带请求头 / SSE），隔离做不到
    ///   （guest 的配置宿主读不到）→ Partial；技能不挂载，走 `instructions` 提示词回退 → Partial。
    fn injection_profile(&self) -> crate::InjectionProfile {
        use crate::injection_profile::*;
        InjectionProfile {
            mcp: McpInjection {
                ccpanes: McpChannel::SessionFile,
                ctl_proxy: false,
                shared: true,
                workspace: true,
                transports: vec![McpTransport::StdioBridge, McpTransport::Http],
                remote_headers: true,
                isolation: McpIsolation::Full,
                launch_identity: true,
                hub: false,
            },
            skills: SkillsInjection {
                mount: SkillMount::ConfigArray,
                prompt_fallback: true,
                native_sources: vec![],
            },
            runtimes: InjectionRuntimes {
                wsl: RuntimeInjection {
                    launch: true,
                    mcp: RuntimeSupport::Partial,
                    skills: RuntimeSupport::Partial,
                },
                ssh: RuntimeInjection::launch_only(),
            },
        }
    }

    /// 载荷由我们自己的插件（`assets/opencode/ccpanes-plugin.js`）拼，只带工具名。
    fn decode_hook(&self, payload: &serde_json::Value) -> crate::HookInfo {
        crate::HookInfo {
            tool_name: crate::hook_turn::text_field(payload, &["tool"]),
            ..crate::HookInfo::default()
        }
    }

    fn project_hooks(&self) -> Vec<ProjectHookDefinition> {
        vec![ProjectHookDefinition {
            name: OPENCODE_PLUGIN_HOOK.to_string(),
            label: "编排自动回报（CC-Panes 插件）".to_string(),
        }]
    }

    fn get_project_hook_statuses(&self, project_path: &Path) -> Result<Vec<ProjectHookStatus>> {
        let plugin_path = Self::plugin_path(project_path);
        let installed = std::fs::read_to_string(&plugin_path)
            .map(|content| content == CCPANES_PLUGIN_JS)
            .unwrap_or(false);
        let reason = plugin_path
            .is_file()
            .then_some(installed)
            .filter(|installed| !installed)
            .map(|_| "plugin path is user-owned; CC-Panes will not overwrite it".to_string());
        Ok(vec![ProjectHookStatus {
            name: OPENCODE_PLUGIN_HOOK.to_string(),
            label: "编排自动回报（CC-Panes 插件）".to_string(),
            enabled: installed,
            supported: true,
            reason,
        }])
    }

    fn sync_project_hooks(
        &self,
        project_path: &Path,
        _hook_binary_path: Option<&Path>,
        desired: &HashMap<String, bool>,
    ) -> Result<()> {
        // opencode 不依赖 cc-panes-cli-hook 二进制：插件源码内嵌、直接写入项目。
        let plugin_path = Self::plugin_path(project_path);
        let enabled = desired.get(OPENCODE_PLUGIN_HOOK).copied().unwrap_or(true);
        if enabled {
            match write_atomic_if_absent(&plugin_path, CCPANES_PLUGIN_JS.as_bytes())? {
                true => {}
                false => {
                    let content = std::fs::read_to_string(&plugin_path)?;
                    if content != CCPANES_PLUGIN_JS {
                        warn!(
                            path = %plugin_path.display(),
                            "opencode: refusing to overwrite user-owned plugin"
                        );
                    }
                }
            }
        } else if plugin_path.is_file() {
            if std::fs::read_to_string(&plugin_path)? == CCPANES_PLUGIN_JS {
                std::fs::remove_file(&plugin_path)?;
            } else {
                warn!(
                    path = %plugin_path.display(),
                    "opencode: refusing to remove user-owned plugin"
                );
            }
        }
        Ok(())
    }

    fn cleanup_project_hooks(&self, project_path: &Path) -> Result<Vec<PathBuf>> {
        let plugin_path = Self::plugin_path(project_path);
        if !plugin_path.is_file() {
            return Ok(Vec::new());
        }
        let content = std::fs::read_to_string(&plugin_path)?;
        if content != CCPANES_PLUGIN_JS {
            return Ok(Vec::new());
        }
        std::fs::remove_file(&plugin_path)?;
        Ok(vec![plugin_path])
    }

    /// YOLO、系统提示词与供应商都写在每会话 `OPENCODE_CONFIG` 里（本机与 WSL 由调用方写好）；
    /// SSH 送不过去这份文件，只能报「已丢弃」。
    fn launch_args(&self, input: &LaunchArgsInput<'_>) -> Result<LaunchArgs> {
        let mut args = Vec::new();
        if let Some(model_id) = Self::qualified_model_id(input.provider, input.model_id()) {
            push_flag(&mut args, "--model", model_id);
        }
        if let Some(resume_id) = input.resume_id {
            push_flag(&mut args, "--session", resume_id);
        }
        // 位置参数是 [project]（启动目录），prompt 必须走 --prompt，否则启动即报
        // "Failed to change directory to <prompt>" 退出。
        if let Some(prompt) = input.initial_prompt {
            push_flag(&mut args, "--prompt", prompt);
        }
        let mut unsupported = vec![
            LaunchOption::Effort,
            LaunchOption::Verbose,
            LaunchOption::MaxTurns,
            LaunchOption::ExtraArgs,
        ];
        if input.runtime == LaunchRuntime::Ssh {
            unsupported.extend([
                LaunchOption::Yolo,
                LaunchOption::SystemPrompt,
                LaunchOption::ProviderSelection,
            ]);
        }
        Ok(LaunchArgs {
            args,
            env: Default::default(),
            dropped: input.dropped(&unsupported),
        })
    }

    fn build_command(&self, ctx: &CliAdapterContext) -> Result<CliCommandResult> {
        let custom_tui_config = std::env::var_os("OPENCODE_TUI_CONFIG");
        let user_tui_config = Self::default_user_config_path("tui.json");
        let user_main_config = std::env::var_os("OPENCODE_CONFIG")
            .map(PathBuf::from)
            .or_else(|| Self::default_user_config_path("opencode.json"));
        let user_theme_path = Self::default_user_config_path("themes/ccpanes.json");
        self.build_command_with_config_sources(
            ctx,
            custom_tui_config.as_deref(),
            user_tui_config.as_deref(),
            user_main_config.as_deref(),
            user_theme_path.as_deref(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::CliProvider;

    fn fresh_data_dir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("ccpanes_oc_{}_{}", name, std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn ctx(data_dir: std::path::PathBuf) -> CliAdapterContext {
        let project_path = data_dir.join("project");
        std::fs::create_dir_all(&project_path).unwrap();
        CliAdapterContext {
            session_id: "sess-1".to_string(),
            project_path: project_path.to_string_lossy().into_owned(),
            workspace_path: None,
            provider: None,
            executable_override: None,
            adapter_options: Default::default(),
            resume_id: None,
            issued_session_id: None,
            skip_mcp: false,
            skip_ccpanes_mcp: false,
            yolo_mode: false,
            append_system_prompt: None,
            initial_prompt: None,
            orchestrator_port: None,
            orchestrator_token: None,
            launch_id: None,
            data_dir,
            shared_mcp_urls: HashMap::new(),
            shared_mcp_stdio: Default::default(),
            shared_mcp_remote: Default::default(),
            hub_covered_mcp_servers: Vec::new(),
            allowed_mcp_server_ids: Vec::new(),
            disable_unlisted_mcp_servers: false,
            skill_mount_paths: Vec::new(),
            workspace_mcp_servers: Default::default(),
        }
    }

    fn read_config(path: &str) -> serde_json::Value {
        serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
    }

    fn write_config(path: &Path, config: serde_json::Value) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(path, serde_json::to_vec(&config).unwrap()).unwrap();
    }

    #[test]
    fn managed_config_write_failure_aborts_launch_instead_of_using_native_config() {
        let dir = fresh_data_dir("managed_write_failure");
        let mut context = ctx(dir.clone());
        let blocked_data_dir = dir.join("not-a-directory");
        std::fs::write(&blocked_data_dir, "blocked").unwrap();
        context.data_dir = blocked_data_dir;
        context.provider = Some(CliProvider {
            id: "managed".to_string(),
            name: "Managed".to_string(),
            provider_type: "opencode".to_string(),
            api_key: Some("test-secret".to_string()),
            base_url: Some("https://example.test/v1".to_string()),
            region: None,
            project_id: None,
            aws_profile: None,
            config_dir: None,
            codex_wire_api: None,
            is_default: false,
            disable_telemetry: false,
        });

        let result = OpenCodeAdapter::new().build_command_with_config_sources(
            &context,
            Some(OsStr::new("existing-tui-config")),
            None,
            None,
            None,
        );
        let error = match result {
            Err(error) => error,
            Ok(_) => panic!("managed config failure must abort the launch"),
        };

        assert!(error
            .to_string()
            .contains("Managed OpenCode session configuration could not be written"));
        assert!(!error.to_string().contains("test-secret"));
    }

    fn project_theme_path(ctx: &CliAdapterContext) -> PathBuf {
        Path::new(
            ctx.workspace_path
                .as_deref()
                .unwrap_or(ctx.project_path.as_str()),
        )
        .join(".opencode/themes/ccpanes.json")
    }

    #[test]
    fn tui_config_defaults_to_ccpanes_theme() {
        let c = ctx(fresh_data_dir("tui_default"));

        let path = OpenCodeAdapter::new()
            .write_session_tui_config(&c, None, None, None, None)
            .unwrap()
            .expect("tui config should be written");
        let cfg = read_config(&path);

        assert_eq!(cfg["$schema"], "https://opencode.ai/tui.json");
        assert_eq!(cfg["theme"], "ccpanes");
        assert!(path.ends_with("ccpanes-tui.json"));
        assert!(!c
            .data_dir
            .join("cli-adapters/opencode/sess-1/tui.json")
            .exists());
    }

    #[test]
    fn tui_config_preserves_user_theme_and_settings() {
        let data_dir = fresh_data_dir("tui_user_theme");
        let user_config = data_dir.join("user-tui.json");
        write_config(
            &user_config,
            serde_json::json!({
                "theme": "catppuccin",
                "mouse": false
            }),
        );
        let c = ctx(data_dir);

        let path = OpenCodeAdapter::new()
            .write_session_tui_config(&c, None, Some(&user_config), None, None)
            .unwrap()
            .expect("tui config should be written");
        let cfg = read_config(&path);

        assert_eq!(cfg["theme"], "catppuccin");
        assert_eq!(cfg["mouse"], false);
        assert!(!project_theme_path(&c).exists());
    }

    #[test]
    fn tui_config_adds_ccpanes_theme_to_user_settings_without_theme() {
        let data_dir = fresh_data_dir("tui_user_settings");
        let user_config = data_dir.join("user-tui.json");
        write_config(
            &user_config,
            serde_json::json!({
                "scroll_speed": 2,
                "diff_style": "stacked"
            }),
        );
        let c = ctx(data_dir);

        let path = OpenCodeAdapter::new()
            .write_session_tui_config(&c, None, Some(&user_config), None, None)
            .unwrap()
            .expect("tui config should be written");
        let cfg = read_config(&path);

        assert_eq!(cfg["theme"], "ccpanes");
        assert_eq!(cfg["scroll_speed"], 2);
        assert_eq!(cfg["diff_style"], "stacked");
    }

    #[test]
    fn tui_config_skips_injection_when_user_config_cannot_be_merged() {
        let data_dir = fresh_data_dir("tui_invalid_user_config");
        let user_config = data_dir.join("user-tui.json");
        std::fs::write(&user_config, "{ invalid json").unwrap();
        let c = ctx(data_dir.clone());

        let path = OpenCodeAdapter::new()
            .write_session_tui_config(&c, None, Some(&user_config), None, None)
            .unwrap();

        assert!(path.is_none());
        assert!(!data_dir
            .join("cli-adapters/opencode/sess-1/ccpanes-tui.json")
            .exists());
    }

    #[test]
    fn tui_config_preserves_legacy_user_theme_from_main_config() {
        let data_dir = fresh_data_dir("legacy_user_theme");
        let user_tui_config = data_dir.join("user-tui.json");
        let user_main_config = data_dir.join("user-opencode.json");
        write_config(&user_tui_config, serde_json::json!({ "mouse": false }));
        write_config(&user_main_config, serde_json::json!({ "theme": "dracula" }));
        let c = ctx(data_dir);

        let path = OpenCodeAdapter::new()
            .write_session_tui_config(
                &c,
                None,
                Some(&user_tui_config),
                Some(&user_main_config),
                None,
            )
            .unwrap()
            .expect("tui config should be written");
        let cfg = read_config(&path);

        assert_eq!(cfg["theme"], "dracula");
        assert_eq!(cfg["mouse"], false);
        assert!(!project_theme_path(&c).exists());
    }

    #[test]
    fn main_config_injects_ccpanes_theme_for_legacy_versions() {
        let c = ctx(fresh_data_dir("legacy_main_theme"));
        let theme = serde_json::json!("ccpanes");

        let path = OpenCodeAdapter::new()
            .write_session_config(&c, Some(&theme))
            .unwrap()
            .expect("main config should be written");
        let cfg = read_config(&path);

        assert_eq!(cfg["theme"], "ccpanes");
    }

    #[test]
    fn session_configs_inject_same_theme_through_both_channels() {
        let mut c = ctx(fresh_data_dir("dual_theme_channels"));
        c.skip_mcp = true;

        let env = OpenCodeAdapter::new()
            .write_session_configs(&c, None, None, None, None)
            .unwrap();
        let main_path = env
            .get("OPENCODE_CONFIG")
            .expect("legacy main config should be injected");
        let tui_path = env
            .get("OPENCODE_TUI_CONFIG")
            .expect("dedicated tui config should be injected");

        assert_eq!(read_config(main_path)["theme"], "ccpanes");
        assert_eq!(read_config(tui_path)["theme"], "ccpanes");
        let theme = read_config(project_theme_path(&c).to_str().unwrap());
        assert_eq!(theme["$schema"], "https://opencode.ai/theme.json");
        assert_eq!(theme["theme"]["background"], "transparent");
        assert_eq!(theme["theme"].as_object().unwrap().len(), 50);
        assert!(tui_path.ends_with("ccpanes-tui.json"));
        assert!(!std::path::Path::new(main_path)
            .with_file_name("tui.json")
            .exists());
    }

    #[test]
    fn session_configs_write_theme_to_workspace_launch_root() {
        let data_dir = fresh_data_dir("workspace_theme_root");
        let mut c = ctx(data_dir.clone());
        c.skip_mcp = true;
        let workspace_path = data_dir.join("workspace");
        std::fs::create_dir_all(&workspace_path).unwrap();
        c.workspace_path = Some(workspace_path.to_string_lossy().into_owned());
        let original_project_theme_path =
            Path::new(&c.project_path).join(".opencode/themes/ccpanes.json");

        OpenCodeAdapter::new()
            .write_session_configs(&c, None, None, None, None)
            .unwrap();

        assert!(project_theme_path(&c).is_file());
        assert!(!original_project_theme_path.exists());
    }

    #[test]
    fn ccpanes_theme_is_mode_independent_and_transparent() {
        let config: serde_json::Value = serde_json::from_str(CCPANES_THEME_JSON).unwrap();
        let theme = config["theme"].as_object().unwrap();

        assert_eq!(theme.len(), 50);
        for (name, value) in theme {
            assert!(
                value.is_string(),
                "theme color {name} must not depend on dark/light mode: {value}"
            );
        }
        assert_eq!(theme["background"], "transparent");
        assert_eq!(theme["backgroundPanel"], "transparent");
        assert_eq!(theme["backgroundElement"], "transparent");
        assert!(theme.get("backgroundMenu").is_none());
        assert_eq!(theme["diffAddedBg"], "#20303b");
        assert_eq!(theme["diffRemovedBg"], "#37222c");
        assert_eq!(theme["diffContextBg"], "#141414");
        assert_eq!(theme["diffAddedLineNumberBg"], "#1b2b34");
        assert_eq!(theme["diffRemovedLineNumberBg"], "#2d1f26");
        assert_eq!(theme["text"], "#eeeeee");
        assert_eq!(theme["primary"], "#fab283");
        assert!(!CCPANES_THEME_JSON.contains("lightStep"));
    }

    #[test]
    fn build_command_injects_native_absolute_session_config_paths() {
        let mut c = ctx(fresh_data_dir("build_command_session_paths"));
        c.executable_override = Some("opencode-test-executable".to_string());
        c.skip_mcp = true;

        let cmd = OpenCodeAdapter::new()
            .build_command_with_config_sources(&c, None, None, None, None)
            .unwrap();

        for key in ["OPENCODE_CONFIG", "OPENCODE_TUI_CONFIG"] {
            let path = Path::new(cmd.env_inject.get(key).unwrap());
            assert!(path.is_absolute(), "{key} must use a native absolute path");
            assert!(path.is_file(), "{key} must reference an existing file");
            assert!(path.starts_with(OpenCodeAdapter::adapter_root(&c)));
        }
        assert!(read_config(cmd.env_inject.get("OPENCODE_CONFIG").unwrap())
            .get("permission")
            .is_none());
        assert!(project_theme_path(&c).is_file());
    }

    #[test]
    fn yolo_mode_injects_allow_permission_into_session_config() {
        let mut c = ctx(fresh_data_dir("yolo_permission"));
        c.executable_override = Some("opencode-test-executable".to_string());
        c.skip_mcp = true;
        c.yolo_mode = true;

        let cmd = OpenCodeAdapter::new()
            .build_command_with_config_sources(&c, None, None, None, None)
            .unwrap();

        let config_path = cmd
            .env_inject
            .get("OPENCODE_CONFIG")
            .expect("YOLO mode must inject a per-session OpenCode config");
        let config = read_config(config_path);
        assert_eq!(
            config.get("permission").and_then(serde_json::Value::as_str),
            Some("allow")
        );
    }

    #[test]
    fn session_configs_skip_both_theme_channels_for_custom_tui_env() {
        let mut c = ctx(fresh_data_dir("custom_tui_channels"));
        c.skip_mcp = true;
        c.append_system_prompt = Some("keep non-theme config".to_string());

        let env = OpenCodeAdapter::new()
            .write_session_configs(
                &c,
                Some(std::ffi::OsStr::new("/custom/opencode/tui.json")),
                None,
                None,
                None,
            )
            .unwrap();

        let main_path = env
            .get("OPENCODE_CONFIG")
            .expect("non-theme main config should still be injected");
        assert!(read_config(main_path).get("theme").is_none());
        assert!(!env.contains_key("OPENCODE_TUI_CONFIG"));
        assert!(!project_theme_path(&c).exists());
    }

    #[test]
    fn session_configs_clear_owned_legacy_migration_files_on_relaunch() {
        let mut c = ctx(fresh_data_dir("legacy_migration_relaunch"));
        c.skip_mcp = true;
        let adapter = OpenCodeAdapter::new();
        let first = adapter
            .write_session_configs(&c, None, None, None, None)
            .unwrap();
        let main_path = std::path::PathBuf::from(first.get("OPENCODE_CONFIG").unwrap());
        let migrated_tui = main_path.with_file_name("tui.json");
        let migration_backup =
            std::path::PathBuf::from(format!("{}.tui-migration.bak", main_path.to_string_lossy()));
        std::fs::write(&migrated_tui, r#"{"theme":"ccpanes"}"#).unwrap();
        std::fs::write(&migration_backup, r#"{"theme":"ccpanes"}"#).unwrap();

        let second = adapter
            .write_session_configs(&c, None, None, None, None)
            .unwrap();

        assert!(!migrated_tui.exists());
        assert!(!migration_backup.exists());
        assert_eq!(
            read_config(second.get("OPENCODE_CONFIG").unwrap())["theme"],
            "ccpanes"
        );
    }

    #[test]
    fn session_configs_respect_workspace_theme_without_writing_ccpanes_theme() {
        let data_dir = fresh_data_dir("workspace_theme");
        let mut c = ctx(data_dir.clone());
        c.skip_mcp = true;
        let workspace_path = data_dir.join("workspace");
        std::fs::create_dir_all(&workspace_path).unwrap();
        c.workspace_path = Some(workspace_path.to_string_lossy().into_owned());
        write_config(
            &workspace_path.join(".opencode/tui.json"),
            serde_json::json!({ "theme": "dracula" }),
        );

        let env = OpenCodeAdapter::new()
            .write_session_configs(&c, None, None, None, None)
            .unwrap();

        assert!(!project_theme_path(&c).exists());
        let main = read_config(env.get("OPENCODE_CONFIG").unwrap());
        let tui = read_config(env.get("OPENCODE_TUI_CONFIG").unwrap());
        assert_eq!(main["theme"], "dracula");
        assert_eq!(tui["theme"], "dracula");
    }

    #[test]
    fn session_configs_promote_legacy_project_theme_without_writing_ccpanes_theme() {
        let mut c = ctx(fresh_data_dir("legacy_project_theme"));
        c.skip_mcp = true;
        write_config(
            &Path::new(&c.project_path).join(".opencode/opencode.json"),
            serde_json::json!({ "theme": "gruvbox" }),
        );

        let env = OpenCodeAdapter::new()
            .write_session_configs(&c, None, None, None, None)
            .unwrap();

        assert!(!project_theme_path(&c).exists());
        assert_eq!(
            read_config(env.get("OPENCODE_CONFIG").unwrap())["theme"],
            "gruvbox"
        );
        assert_eq!(
            read_config(env.get("OPENCODE_TUI_CONFIG").unwrap())["theme"],
            "gruvbox"
        );
    }

    #[test]
    fn session_configs_migrate_owned_none_background_theme() {
        let data_dir = fresh_data_dir("legacy_none_background_theme");
        let mut c = ctx(data_dir.clone());
        c.skip_mcp = true;
        let workspace_path = data_dir.join("workspace");
        std::fs::create_dir_all(&workspace_path).unwrap();
        c.workspace_path = Some(workspace_path.to_string_lossy().into_owned());
        let theme_path = project_theme_path(&c);
        let mut legacy: serde_json::Value = serde_json::from_str(CCPANES_THEME_JSON).unwrap();
        let colors = legacy["theme"].as_object_mut().unwrap();
        for key in ["background", "backgroundPanel", "backgroundElement"] {
            colors.insert(key.to_string(), serde_json::json!("none"));
        }
        write_config(&theme_path, legacy);

        let env = OpenCodeAdapter::new()
            .write_session_configs(&c, None, None, None, None)
            .unwrap();

        let migrated = read_config(theme_path.to_str().unwrap());
        assert_eq!(migrated["theme"]["background"], "transparent");
        assert_eq!(migrated["theme"]["backgroundPanel"], "transparent");
        assert_eq!(migrated["theme"]["backgroundElement"], "transparent");
        assert_eq!(
            read_config(env.get("OPENCODE_TUI_CONFIG").unwrap())["theme"],
            "ccpanes"
        );
    }

    #[test]
    fn session_configs_do_not_overwrite_conflicting_project_theme_file() {
        let mut c = ctx(fresh_data_dir("theme_conflict"));
        c.skip_mcp = true;
        c.append_system_prompt = Some("keep non-theme config".to_string());
        let theme_path = project_theme_path(&c);
        write_config(
            &theme_path,
            serde_json::json!({
                "$schema": "https://opencode.ai/theme.json",
                "theme": { "background": "#123456" }
            }),
        );

        let env = OpenCodeAdapter::new()
            .write_session_configs(&c, None, None, None, None)
            .unwrap();

        assert_eq!(
            read_config(theme_path.to_str().unwrap())["theme"]["background"],
            "#123456"
        );
        assert!(!env.contains_key("OPENCODE_TUI_CONFIG"));
        assert!(read_config(env.get("OPENCODE_CONFIG").unwrap())
            .get("theme")
            .is_none());
    }

    #[test]
    fn session_configs_do_not_shadow_user_global_ccpanes_theme() {
        let mut c = ctx(fresh_data_dir("global_theme_conflict"));
        c.skip_mcp = true;
        c.append_system_prompt = Some("keep non-theme config".to_string());
        let user_theme = c.data_dir.join("user/themes/ccpanes.json");
        write_config(
            &user_theme,
            serde_json::json!({
                "$schema": "https://opencode.ai/theme.json",
                "theme": { "background": "#654321" }
            }),
        );

        let env = OpenCodeAdapter::new()
            .write_session_configs(&c, None, None, None, Some(&user_theme))
            .unwrap();

        assert!(!project_theme_path(&c).exists());
        assert_eq!(
            read_config(user_theme.to_str().unwrap())["theme"]["background"],
            "#654321"
        );
        assert!(!env.contains_key("OPENCODE_TUI_CONFIG"));
        assert!(read_config(env.get("OPENCODE_CONFIG").unwrap())
            .get("theme")
            .is_none());
    }

    #[test]
    fn config_injects_orchestrator_mcp_with_bearer() {
        let mut c = ctx(fresh_data_dir("mcp"));
        c.orchestrator_port = Some(8123);
        c.orchestrator_token = Some("tok-xyz".to_string());
        c.launch_id = Some("launch-9".to_string());

        let path = OpenCodeAdapter::new()
            .write_session_config(&c, None)
            .unwrap()
            .expect("config should be written");
        let cfg = read_config(&path);
        let ccpanes = &cfg["mcp"]["ccpanes"];
        assert_eq!(ccpanes["type"], "remote");
        assert_eq!(ccpanes["enabled"], true);
        assert_eq!(ccpanes["headers"]["Authorization"], "Bearer tok-xyz");
        let url = ccpanes["url"].as_str().unwrap();
        assert!(url.contains("127.0.0.1:8123/mcp?token=tok-xyz"));
        assert!(url.contains("launchId=launch-9"));
    }

    #[test]
    fn config_skips_mcp_when_skip_mcp_set() {
        let mut c = ctx(fresh_data_dir("skip"));
        c.skip_mcp = true;
        c.orchestrator_port = Some(8123);
        c.orchestrator_token = Some("tok".to_string());
        // 仅 MCP 可注入但被 skip → 无内容 → None
        assert!(OpenCodeAdapter::new()
            .write_session_config(&c, None)
            .unwrap()
            .is_none());
    }

    /// docs/110 批 3：隔离时项目里没被选中的 server 经 `OPENCODE_CONFIG_CONTENT` 禁用，
    /// 我们自己注入的与启动档允许的不动；不隔离时不注入该变量。
    #[test]
    fn isolation_disables_unselected_project_servers_via_config_content() {
        let mut c = ctx(fresh_data_dir("isolation"));
        c.executable_override = Some("/test-bin/opencode".to_string());
        let project = std::path::PathBuf::from(&c.project_path);
        std::fs::create_dir_all(project.join(".git")).unwrap();
        write_config(
            &project.join("opencode.json"),
            serde_json::json!({ "mcp": {
                "proj-only": { "type": "local", "command": ["proj-only-cmd"], "enabled": true },
                "picked": { "type": "local", "command": ["picked-cmd"] },
                "shared-a": { "type": "local", "command": ["shadowed"] }
            }}),
        );
        c.shared_mcp_urls
            .insert("shared-a".to_string(), "http://127.0.0.1:9/mcp".to_string());
        let adapter = OpenCodeAdapter::new();
        let build = |c: &CliAdapterContext| {
            adapter
                .build_command_with_config_sources(c, None, None, None, None)
                .unwrap()
                .env_inject
        };
        assert!(!build(&c).contains_key("OPENCODE_CONFIG_CONTENT"));

        c.disable_unlisted_mcp_servers = true;
        c.allowed_mcp_server_ids = vec!["picked".to_string(), "shared-a".to_string()];
        let env = build(&c);
        let content: serde_json::Value =
            serde_json::from_str(&env["OPENCODE_CONFIG_CONTENT"]).unwrap();
        assert_eq!(content["mcp"]["proj-only"]["enabled"], false);
        assert!(content["mcp"].get("picked").is_none());
        assert!(content["mcp"].get("shared-a").is_none());
        assert!(!env["OPENCODE_CONFIG_CONTENT"].contains("proj-only-cmd"));
    }

    #[test]
    fn config_writes_instructions_file() {
        let mut c = ctx(fresh_data_dir("instr"));
        c.append_system_prompt = Some("you are a worker".to_string());

        let path = OpenCodeAdapter::new()
            .write_session_config(&c, None)
            .unwrap()
            .unwrap();
        let cfg = read_config(&path);
        let instr_path = cfg["instructions"][0].as_str().unwrap();
        assert_eq!(
            std::fs::read_to_string(instr_path).unwrap(),
            "you are a worker"
        );
    }

    #[test]
    fn config_injects_provider_credentials() {
        let mut c = ctx(fresh_data_dir("prov"));
        c.provider = Some(CliProvider {
            id: "p1".to_string(),
            name: "My OpenAI".to_string(),
            provider_type: "open_ai".to_string(),
            api_key: Some("sk-abc".to_string()),
            base_url: Some("https://proxy.example/v1".to_string()),
            ..Default::default()
        });

        let path = OpenCodeAdapter::new()
            .write_session_config(&c, None)
            .unwrap()
            .unwrap();
        let cfg = read_config(&path);
        let opts = &cfg["provider"]["openai"]["options"];
        assert_eq!(opts["apiKey"], "sk-abc");
        assert_eq!(opts["baseURL"], "https://proxy.example/v1");
    }

    #[test]
    fn sync_project_hooks_installs_and_removes_plugin() {
        let dir = fresh_data_dir("hooks");
        let adapter = OpenCodeAdapter::new();
        let plugin = OpenCodeAdapter::plugin_path(&dir);

        // 默认/启用 → 写入插件
        adapter
            .sync_project_hooks(&dir, None, &HashMap::new())
            .unwrap();
        assert!(plugin.is_file());
        assert!(std::fs::read_to_string(&plugin)
            .unwrap()
            .contains("ccpanes"));

        let statuses = adapter.get_project_hook_statuses(&dir).unwrap();
        assert_eq!(statuses[0].name, "ccpanes-plugin");
        assert!(statuses[0].enabled && statuses[0].supported);

        // 关闭 → 移除插件
        adapter
            .sync_project_hooks(
                &dir,
                None,
                &HashMap::from([("ccpanes-plugin".to_string(), false)]),
            )
            .unwrap();
        assert!(!plugin.is_file());
        assert!(!adapter.get_project_hook_statuses(&dir).unwrap()[0].enabled);
    }

    #[test]
    fn sync_project_hooks_does_not_overwrite_or_remove_user_plugin() {
        let dir = fresh_data_dir("user-owned-hook");
        let adapter = OpenCodeAdapter::new();
        let plugin = OpenCodeAdapter::plugin_path(&dir);
        std::fs::create_dir_all(plugin.parent().unwrap()).unwrap();
        std::fs::write(&plugin, "export default { user: true };\n").unwrap();

        adapter
            .sync_project_hooks(&dir, None, &HashMap::new())
            .unwrap();
        assert_eq!(
            std::fs::read_to_string(&plugin).unwrap(),
            "export default { user: true };\n"
        );
        assert!(!adapter.get_project_hook_statuses(&dir).unwrap()[0].enabled);

        adapter
            .sync_project_hooks(
                &dir,
                None,
                &HashMap::from([("ccpanes-plugin".to_string(), false)]),
            )
            .unwrap();
        assert!(plugin.is_file());
    }

    #[test]
    fn session_config_writes_are_isolated_and_replaced_atomically() {
        let dir = fresh_data_dir("atomic-config");
        let adapter = OpenCodeAdapter::new();
        let first = ctx(dir.clone());
        let mut second = ctx(dir);
        second.session_id = "sess-2".to_string();
        let first_path = adapter
            .write_session_config(&first, Some(&serde_json::json!("ccpanes")))
            .unwrap()
            .unwrap();
        let second_path = adapter
            .write_session_config(&second, Some(&serde_json::json!("ccpanes")))
            .unwrap()
            .unwrap();
        assert_ne!(first_path, second_path);
        assert!(Path::new(&first_path).is_file());
        assert!(Path::new(&second_path).is_file());
    }

    #[test]
    fn build_command_passes_initial_prompt_via_prompt_flag() {
        let mut c = ctx(fresh_data_dir("prompt"));
        // override 跳过可执行解析，测试不依赖本机安装 opencode
        c.executable_override = Some("/usr/bin/opencode".to_string());
        c.skip_mcp = true;
        c.initial_prompt = Some("fix the login bug".to_string());

        let cmd = OpenCodeAdapter::new().build_command(&c).unwrap();
        // prompt 必须走 --prompt flag，不能作为 [project] 位置参数
        assert_eq!(
            cmd.args,
            vec!["--prompt".to_string(), "fix the login bug".to_string()]
        );
    }

    #[test]
    fn build_command_keeps_full_tui() {
        let mut c = ctx(fresh_data_dir("transparent_terminal"));
        c.executable_override = Some("/usr/bin/opencode".to_string());

        let cmd = OpenCodeAdapter::new().build_command(&c).unwrap();

        assert!(!cmd.args.iter().any(|arg| arg == "--mini"));
        assert!(!cmd.args.iter().any(|arg| arg == "--minimal"));
    }

    #[test]
    fn build_command_qualifies_selected_model_and_places_it_before_resume() {
        let mut c = ctx(fresh_data_dir("model"));
        c.executable_override = Some("/usr/bin/opencode".to_string());
        c.provider = Some(CliProvider {
            id: "openai-provider".to_string(),
            name: "OpenAI Provider".to_string(),
            provider_type: "open_ai".to_string(),
            ..Default::default()
        });
        c.adapter_options
            .insert("__ccpanesModelId".to_string(), serde_json::json!("gpt-5.4"));
        c.resume_id = Some("oc-session-42".to_string());
        c.initial_prompt = Some("continue".to_string());

        let result = OpenCodeAdapter::new()
            .build_command_with_config_sources(&c, None, None, None, None)
            .unwrap();

        assert_eq!(
            result.args,
            vec![
                "--model",
                "openai/gpt-5.4",
                "--session",
                "oc-session-42",
                "--prompt",
                "continue",
            ]
        );
    }

    #[test]
    fn build_command_does_not_double_prefix_qualified_model() {
        let mut c = ctx(fresh_data_dir("qualified_model"));
        c.executable_override = Some("/usr/bin/opencode".to_string());
        c.provider = Some(CliProvider {
            id: "anthropic-provider".to_string(),
            name: "Anthropic Provider".to_string(),
            provider_type: "anthropic".to_string(),
            ..Default::default()
        });
        c.adapter_options.insert(
            "__ccpanesModelId".to_string(),
            serde_json::json!("custom/claude-sonnet-4-6"),
        );

        let result = OpenCodeAdapter::new()
            .build_command_with_config_sources(&c, None, None, None, None)
            .unwrap();

        assert_eq!(result.args, vec!["--model", "custom/claude-sonnet-4-6"]);
    }

    #[test]
    fn build_command_appends_resume_session() {
        let mut c = ctx(fresh_data_dir("resume"));
        c.resume_id = Some("oc-session-42".to_string());
        // resolve_launch 会解析 opencode 可执行；本机未必装 → 直接验证 args 构造逻辑
        // 通过 build_command 的前半段不可单独取，故改为断言 resume flag 拼接：
        let result = OpenCodeAdapter::new().build_command(&c);
        if let Ok(cmd) = result {
            let joined = cmd.args.join(" ");
            assert!(joined.contains("--session oc-session-42"));
        }
        // 若 opencode 未安装，resolve_launch 报错，跳过断言（CI 环境无 opencode）。
    }
}
