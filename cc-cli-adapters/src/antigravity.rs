//! Google Antigravity CLI（`agy`）适配器：检测 + 启动 + 交互会话 + Gemini 类型供应商
//!
//! 事实来源：官方仓库 google-antigravity/antigravity-cli 的 README / install 脚本，以及
//! **2026-11-22 用 agy 1.5.14 实测**（`agy --help`、`agy help acp`、`agy changelog`、安装包内置
//! 的 `builtin/skills/agy-customizations/docs`，临时 HOME / 临时 `--gemini_dir` 下真实启动）：
//! - 安装：Unix 落 `~/.local/bin/agy`（已在 `home_fallback_cli_dirs` 兜底探测）；
//!   Windows 落 `%LOCALAPPDATA%\agy\bin\agy.exe`（见 `windows_user_cli_dirs`）。
//! - `--version` 打印 `1.5.14`；无参 `agy` 直接进 TUI，没登录时停在「Select login method」。
//! - `--dangerously-skip-permissions` → YOLO；`-i, --prompt-interactive <prompt>` 带初始 prompt
//!   进交互会话（`-p` 是 headless print，跑完即退，**不能**当初始 prompt）；
//!   `--conversation <id>` 续接会话（未知 id 只警告 `conversation ... not found` 并照常启动）。
//!   会话 id 不能预先发号（未知 id 只警告），由 SessionStart hook 的 `conversationId` 回报
//!   （[`crate::antigravity_hooks`]，来源 `hook`）；2026-12-13 实测 `--conversation <id>` 续接后
//!   模型记得上一轮内容。续接的会话**不再触发 SessionStart**（`-p` 续接只触发 PreInvocation /
//!   Stop，交互续接一个 hook 都不触发），续接会话的状态只靠 OSC 7501。
//! - `--add-dir <dir>`：把目录加进工作区（日志 `workspaceDirs=[项目, staging]`）。
//! - `--settings <json|文件>`：本次会话的设置，不落盘。
//! - 数据目录：一律 `$HOME/.gemini`（`config/`、`antigravity-cli/` 含会话历史与日志）。
//!   **`GEMINI_HOME`、`ANTIGRAVITY_GEMINI_DIR`、`ANTIGRAVITY_APP_DATA_DIR` 都不认**；能换目录的
//!   只有 `--help` 不列的 `--gemini_dir <目录>`（交互界面和 `agy acp` 都认，下划线写法）。
//! - 登录：`agy acp --login`（顶层 `agy --login` 报 `flags provided but not defined`），打印
//!   Google 登录链接，等用户贴回授权码。带 `SSH_CONNECTION` 时日志为
//!   "Using file-based token storage because SSH session detected"（不进钥匙串）。
//!
//! 供应商（只接 `gemini` 类型）：
//! - 登录账号 → `--gemini_dir <账号目录>`（+ 通用环境变量层的 `SSH_CONNECTION`）。
//! - 密钥账号 → `GEMINI_API_KEY`（通用环境变量层注入）+ `--settings {"modelProvider":"gemini"}`。
//!   只给环境变量不够：agy 仍要求登录（"Auth mode is unspecified"）；加上设置后日志为
//!   "ChainedAuth: authenticated via gemini_api_key"，请求直达 generativelanguage.googleapis.com。
//!   自定义地址用 `GOOGLE_GEMINI_BASE_URL`（CHANGELOG）。
//! - 默认登录 → 不加参数，用 agy 自己在 `~/.gemini` 里的登录。
//!
//! 多目录（workspace）：工作空间启动时 cwd 是工作空间根，项目路径经 `--add-dir` 加进工作区
//! （与 Claude 同口径；1.5.22 实测 `--add-dir` 可重复，hook 输入的 `workspacePaths` 列出全部目录）。
//!
//! 推理强度（`--effort low|medium|high|xhigh|max`）：档位**按模型而定**，传了当前模型没有的档位
//! agy 直接退出（1.5.22 实测 `--effort xhigh` + Gemini 4 Carbon →
//! `gemini-4-carbon has no "xhigh" effort (available: low, medium, high)`，exit 1）。
//! `--effort` 不带 `--model` 时作用于用户在 agy 里选中的模型（CHANGELOG），选中的模型记在
//! `<gemini 目录>/antigravity-cli/settings.json` 的 `model`（显示名，如 `Gemini 4 Carbon (Medium)`）。
//! 按 `agy models`（2026-12）的目录把请求档位**向下收敛**到该模型支持的最高档：
//! Neon / Hydrogen 有 low..xhigh；Carbon、Claude Opus / Sonnet 有 low..high；Orchestrator 没有档位
//! （不传）。没选过模型（设置文件不存在）按默认模型 Carbon 收敛；认不出的模型、设置文件读失败 /
//! 解析失败都不传（`-p` 下传错档位直接退出）。extraArgs 里给了 `--model` / `-m` 时按它收敛。
//!
//! 仍然不接：
//! - `--model`：模型 id 来自 agy 自己的目录（`agy models`），透传不受支持的值可能让启动直接失败。
//! - 会话历史索引（`<gemini 目录>/antigravity-cli/conversations/<uuid>.db`）。
//!
//! 系统提示词：agy 没有 `--append-system-prompt` 类 flag，改由 staging 里的 SessionStart hook
//! 输出 `injectSteps[].systemMessage`（[`crate::antigravity_hooks::stage_system_prompt`]）。
//!
//! 生命周期 hooks：每会话 staging 根的 `.agents/hooks.json`（`--add-dir` 目录的 hooks 不要求信任，
//! 1.5.22 实测），开关按项目物化，详见 [`crate::antigravity_hooks`]。
//! - MCP：**1.5.22 实测只读全局 `<gemini 目录>/config/mcp_config.json`**，工作区
//!   `.agents/mcp_config.json` 不读（`agy mcp list` 为空）。注入走 [`crate::antigravity_mcp`]
//!   的所有权收据合并；旧版本写进项目的那份按收据清理。
//! - 技能：agy 扫 `--add-dir` 工作区根的 `.agents/skills/<name>/SKILL.md`，但**不跟随目录
//!   符号链接**，staging 里这一份用真实拷贝（[`crate::skill_mounts::StagingLayout::agents_skills`]）。
//! - ACP：agy 原生提供 `agy acp`，已在「对 agent 说」引擎表登记（src-tauri
//!   acp_chat_commands.rs），与本适配器的终端启动面无关。

use crate::descriptor::{
    AcpDescriptor, AcpProgram, CliDescriptor, EndpointPreference, HomeDescriptor,
    InstallDescriptor, InstallMethod, ProviderEnvDescriptor, SCRIPT, UNIX, WINDOWS,
};
use crate::launch_args::{
    build_launch_args, nonblank, push_flag, LaunchArgs, LaunchArgsInput, LaunchOption,
    LaunchRuntime, SelectedModel,
};
use crate::{
    extra_args_from_options, CliAdapterContext, CliCommandResult, CliToolAdapter,
    CliToolCapabilities, CliToolInfo,
};
use anyhow::Result;
use std::path::{Path, PathBuf};
use tracing::info;

/// 可执行文件名（官方安装器的落盘名，Windows 为 `agy.exe`）。
pub const ANTIGRAVITY_EXECUTABLE: &str = "agy";
/// YOLO：自动批准全部工具权限请求（官方 CLI reference 的 command-line flags）。
pub const ANTIGRAVITY_YOLO_FLAG: &str = "--dangerously-skip-permissions";
/// 带初始 prompt 的交互启动（`-i` 的长写法）。
pub const ANTIGRAVITY_INITIAL_PROMPT_FLAG: &str = "--prompt-interactive";
/// 按 id 续接会话。
pub const ANTIGRAVITY_RESUME_FLAG: &str = "--conversation";
/// 换掉 `~/.gemini`（整套设置、登录凭据、会话历史）的目录。`--help` 里不列，但交互界面和
/// `agy acp` 都认（1.5.14 实测：只有下划线写法，`--gemini-dir` 在顶层报未定义）。
/// `GEMINI_HOME` / `ANTIGRAVITY_GEMINI_DIR` 等环境变量 agy 都不读。
pub const ANTIGRAVITY_GEMINI_DIR_FLAG: &str = "--gemini_dir";
/// 本次会话的临时设置（不落盘）。
pub const ANTIGRAVITY_SETTINGS_FLAG: &str = "--settings";
/// 密钥账号：agy 只有在 `modelProvider = "gemini"` 时才用 `GEMINI_API_KEY`（CHANGELOG：
/// "Set `modelProvider: \"gemini\"` in settings.json, export `GEMINI_API_KEY`"）；只设环境变量
/// 会停在登录方式选择页（1.5.14 实测）。经 `--settings` 传，不改用户的 settings.json。
pub const ANTIGRAVITY_API_KEY_SETTINGS: &str = r#"{"modelProvider":"gemini"}"#;

/// 供应商账号对应的 agy 参数（本机与 WSL 启动共用）：
/// - 登录账号（`config_dir` 有值）→ `--gemini_dir <账号目录>`；
/// - 密钥账号（有 `api_key`）→ `--settings {"modelProvider":"gemini"}`，密钥本身由通用环境变量层
///   以 `GEMINI_API_KEY` 注入；
/// - 默认登录 / 没有供应商 → 不加参数，用 agy 自己的登录。
pub fn antigravity_provider_args(provider: Option<&crate::CliProvider>) -> Vec<String> {
    let Some(provider) = provider else {
        return Vec::new();
    };
    if let Some(dir) = gemini_dir_override(Some(provider)) {
        return vec![ANTIGRAVITY_GEMINI_DIR_FLAG.to_string(), dir.to_string()];
    }
    if provider
        .api_key
        .as_deref()
        .is_some_and(|key| !key.trim().is_empty())
    {
        return vec![
            ANTIGRAVITY_SETTINGS_FLAG.to_string(),
            ANTIGRAVITY_API_KEY_SETTINGS.to_string(),
        ];
    }
    Vec::new()
}

/// 终端状态协议开关。agy ≥1.4.0 会先探测终端支不支持 OSC 7501，CC-Panes 的 PTY 不应答探测，
/// 所以必须显式 `on`（CHANGELOG：`AGY_CLI_OSC7501=on` for a terminal that supports it but
/// doesn't answer the check）。后端 `osc_state_detect` 解析它得到 working / 等待输入 / done。
pub const ANTIGRAVITY_OSC7501_ENV: &str = "AGY_CLI_OSC7501";

/// 会话环境里的 OSC 7501 开关：用户自己设过（如 `off`）就不覆盖。
fn osc7501_env() -> Option<(String, String)> {
    osc7501_env_given(std::env::var_os(ANTIGRAVITY_OSC7501_ENV))
}

/// [`osc7501_env`] 的纯函数部分（测试不依赖开发者自己的环境变量）。
fn osc7501_env_given(existing: Option<std::ffi::OsString>) -> Option<(String, String)> {
    existing
        .is_none()
        .then(|| (ANTIGRAVITY_OSC7501_ENV.to_string(), "on".to_string()))
}

/// 显式启动目录（启动请求带了 cwd 时）下发给 hook 的环境变量。启动目录未被信任时 agy 的
/// SessionStart 输入里只剩 staging，cli-hook 回报 resume 目录时先退回它（再到工作空间、项目）。
pub const ANTIGRAVITY_LAUNCH_CWD_ENV: &str = "CC_PANES_LAUNCH_CWD";

fn explicit_launch_cwd(ctx: &CliAdapterContext) -> Option<&str> {
    ctx.adapter_options
        .get(crate::LAUNCH_CWD_OPTION)
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|cwd| !cwd.is_empty())
}

/// 推理强度 flag（`agy --help`：`--effort low|medium|high|xhigh|max`，档位按模型而定）。
pub const ANTIGRAVITY_EFFORT_FLAG: &str = "--effort";

/// 从低到高的全部档位（`agy --help` 的枚举顺序）。
const EFFORT_LEVELS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];

/// 某个模型支持的档位上限（含）在 [`EFFORT_LEVELS`] 里的下标；None = 不传 `--effort`。
///
/// `model` 为 None 表示没有选过模型（agy 用默认模型 Carbon）。依据 `agy models`（1.5.22，
/// 2026-12）：`gemini-4-neon-*` / `gemini-4-hydrogen-*` 有 low..xhigh，`gemini-4-carbon-*`、
/// `claude-opus-5-5-*`、`claude-sonnet-5-5-*` 有 low..high，`gemini-pro-orchestrator*` 没有档位
/// 变体。**认不出的模型不传**：`-p` 下传了模型没有的档位 agy 直接退出（审阅 #4）。
fn effort_ceiling_for_model(model: Option<&str>) -> Option<usize> {
    let Some(model) = model else {
        return Some(2);
    };
    let model = model.to_ascii_lowercase();
    if model.contains("orchestrator") {
        None
    } else if model.contains("neon") || model.contains("hydrogen") {
        Some(3)
    } else if model.contains("carbon")
        || (model.contains("claude") && (model.contains("opus") || model.contains("sonnet")))
    {
        Some(2)
    } else {
        None
    }
}

/// 请求档位收敛到模型支持的最高档：`xhigh` / `max` 在只有 low..high 的模型上落成 `high`；
/// 模型没有档位（Orchestrator）、认不出或请求无效时返回 None（不传 `--effort`）。
/// `model` 为 None = 没选过模型（agy 默认 Carbon）。
pub fn antigravity_effort_for_model(requested: &str, model: Option<&str>) -> Option<&'static str> {
    let requested = effort_level_index(requested)?;
    let ceiling = effort_ceiling_for_model(model)?;
    Some(EFFORT_LEVELS[requested.min(ceiling)])
}

fn effort_level_index(requested: &str) -> Option<usize> {
    EFFORT_LEVELS
        .iter()
        .position(|level| level.eq_ignore_ascii_case(requested.trim()))
}

/// 用户在 agy 里选中的模型（`<gemini 目录>/antigravity-cli/settings.json` 的 `model`）。
/// - `Ok(None)`：文件不存在或没有 `model` 键（agy 用默认模型）；
/// - `Err`：读失败 / JSON 解析失败（调用方记日志并不传 `--effort`）。
fn selected_model(provider: Option<&crate::CliProvider>) -> Result<Option<String>, String> {
    let Some(dir) = crate::antigravity_mcp::gemini_dir(provider) else {
        return Ok(None);
    };
    let path = dir.join("antigravity-cli").join("settings.json");
    let raw = match std::fs::read_to_string(&path) {
        Ok(raw) => raw,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("read {}: {error}", path.display())),
    };
    let settings: serde_json::Value =
        serde_json::from_str(&raw).map_err(|error| format!("parse {}: {error}", path.display()))?;
    Ok(settings
        .get("model")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|model| !model.is_empty())
        .map(str::to_string))
}

/// extraArgs 里给的模型（`--model X` / `--model=X` / `-m X` / `-m=X`，后出现的胜出）：
/// agy 以命令行为准，收敛档位要按它算。
fn model_from_extra_args(args: &[String]) -> Option<String> {
    let mut model = None;
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        if arg == "--model" || arg == "-m" {
            if let Some(value) = iter.next() {
                model = Some(value.clone());
            }
        } else if let Some(value) = arg
            .strip_prefix("--model=")
            .or_else(|| arg.strip_prefix("-m="))
        {
            model = Some(value.to_string());
        }
    }
    model.filter(|model| !model.trim().is_empty())
}

/// 本机启动要按哪个模型收敛推理强度。没请求有效档位、或 extraArgs 已经给了模型时不读设置文件。
fn selected_model_for_launch(ctx: &CliAdapterContext) -> SelectedModel {
    let requested = crate::effort_from_options(&ctx.adapter_options);
    if requested.as_deref().and_then(effort_level_index).is_none()
        || model_from_extra_args(&extra_args_from_options(&ctx.adapter_options)).is_some()
    {
        return SelectedModel::Unknown;
    }
    match selected_model(ctx.provider.as_ref()) {
        Ok(Some(model)) => SelectedModel::Named(model),
        Ok(None) => SelectedModel::CliDefault,
        Err(error) => {
            tracing::warn!(
                session_id = %ctx.session_id,
                %error,
                "antigravity: selected model unreadable, --effort skipped"
            );
            SelectedModel::Unknown
        }
    }
}

/// 要传的 `--effort` 档位；None = 不传（没请求，或模型没有 / 认不出档位）。
fn effort_for_launch(input: &LaunchArgsInput<'_>, extra_args: &[String]) -> Option<&'static str> {
    let requested = crate::effort_from_options(input.adapter_options)?;
    let from_args = model_from_extra_args(extra_args);
    let model = match (&from_args, &input.selected_model) {
        (Some(model), _) | (None, SelectedModel::Named(model)) => Some(model.as_str()),
        (None, SelectedModel::CliDefault) => None,
        (None, SelectedModel::Unknown) => return None,
    };
    antigravity_effort_for_model(&requested, model)
}

/// 详细输出：agy 的 `Verbosity` 设置（`low` / `medium` / `high`，默认 `medium`；`high` 显示每个
/// 工具调用、命令与思考的全文）。只影响 TUI 展示。2026-12-13 实测 `--settings
/// {"verbosity":"high"}` 后 `/config` 里 Verbosity 为 high，不传时为 medium。
pub const ANTIGRAVITY_VERBOSE_SETTINGS_KEY: &str = "verbosity";
const ANTIGRAVITY_VERBOSE_LEVEL: &str = "high";

/// 把 `verbose` 并进供应商参数里的 `--settings` JSON（没有就新加一个 `--settings`）。
fn merge_session_settings(mut args: Vec<String>, verbose: bool) -> Vec<String> {
    if !verbose {
        return args;
    }
    let existing = args
        .iter()
        .position(|arg| arg == ANTIGRAVITY_SETTINGS_FLAG)
        .filter(|index| index + 1 < args.len());
    let mut settings = existing
        .and_then(|index| {
            serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(&args[index + 1])
                .ok()
        })
        .unwrap_or_default();
    settings.insert(
        ANTIGRAVITY_VERBOSE_SETTINGS_KEY.to_string(),
        serde_json::Value::String(ANTIGRAVITY_VERBOSE_LEVEL.to_string()),
    );
    let json = serde_json::Value::Object(settings).to_string();
    match existing {
        Some(index) => args[index + 1] = json,
        None => {
            args.push(ANTIGRAVITY_SETTINGS_FLAG.to_string());
            args.push(json);
        }
    }
    args
}

/// 登录账号的 `--gemini_dir` 目录（换掉 `~/.gemini`）；没有时 None。全局 MCP 配置跟着它走
/// （[`crate::antigravity_mcp::gemini_dir`]）。
pub(crate) fn gemini_dir_override(provider: Option<&crate::CliProvider>) -> Option<&str> {
    provider?
        .config_dir
        .as_deref()
        .map(str::trim)
        .filter(|dir| !dir.is_empty() && !std::path::Path::new(dir).is_file())
}

/// 工作空间启动时要 `--add-dir` 的项目目录：有工作空间路径、且项目路径不是启动目录本身。
fn workspace_project_dir<'a>(input: &LaunchArgsInput<'a>) -> Option<&'a str> {
    input.workspace_path.and_then(nonblank)?;
    nonblank(input.project_path).filter(|project| *project != input.launch_dir)
}

/// 把本次会话的 hooks 文档（项目 hooks + 系统提示词）写进 staging（没有技能 staging 时单独建一个），
/// 返回最终的 staging 目录。什么都没有时原样返回；失败只 warn（hooks 缺失只少了状态上报 /
/// 提示词，不影响启动）。
fn stage_session_hooks(
    ctx: &CliAdapterContext,
    staging: Option<std::path::PathBuf>,
) -> Option<std::path::PathBuf> {
    // 启动目录里有我们的缓存（启动前同步写的）：登记下来，卸载时能找到它
    let launch_dir = std::path::Path::new(ctx.launch_dir());
    if crate::antigravity_hooks::project_hooks_cache_path(launch_dir).is_file() {
        crate::antigravity_hooks::record_hook_cache_dir(&ctx.data_dir, launch_dir);
    }
    let project_doc = crate::antigravity_hooks::session_document(ctx);
    let prompt = ctx
        .append_system_prompt
        .as_deref()
        .map(str::trim)
        .filter(|prompt| !prompt.is_empty());
    if project_doc.is_none() && prompt.is_none() {
        return staging;
    }
    let dir = match staging {
        Some(dir) => dir,
        None => {
            let dir = crate::skill_mounts::session_staging_dir(&ctx.data_dir, &ctx.session_id)?;
            if let Some(root) = dir.parent() {
                crate::skill_mounts::collect_retired_stagings(root, &ctx.session_id);
            }
            if std::fs::symlink_metadata(&dir).is_ok() {
                let _ = std::fs::remove_dir_all(&dir);
            }
            if let Err(error) = std::fs::create_dir_all(&dir) {
                tracing::warn!(dir = %dir.display(), %error, "antigravity: failed to create hooks staging");
                return None;
            }
            dir
        }
    };
    let mut doc = project_doc.unwrap_or_default();
    if let Some(prompt) = prompt {
        match crate::antigravity_hooks::stage_system_prompt(&dir, prompt) {
            Ok((name, body)) => {
                doc.insert(name, body);
            }
            Err(error) => tracing::warn!(%error, "antigravity: failed to stage system prompt"),
        }
    }
    if !doc.is_empty() {
        match crate::antigravity_hooks::write_session_hooks(&dir, &doc) {
            Ok(path) => {
                info!(session_id = %ctx.session_id, hooks = %path.display(), "antigravity: session hooks staged")
            }
            Err(error) => tracing::warn!(%error, "antigravity: failed to stage session hooks"),
        }
    }
    Some(dir)
}

/// 静态知识（docs/124 descriptor 组）。
pub(crate) const DESCRIPTOR: CliDescriptor = CliDescriptor {
    id: "antigravity",
    display_name: "Antigravity",
    product_name: "Antigravity",
    short_name: "Antigravity",
    executable: ANTIGRAVITY_EXECUTABLE,
    always_auto_approves: false,
    // 账号目录替换 `~/.gemini`。agy 1.5.14 实测不读 `GEMINI_HOME`，真正生效的是启动 / 登录命令里的
    // `--gemini_dir <账号目录>`（适配器与 core 的 `login_command` 加）；`GEMINI_HOME` 仍随环境带上，
    // 只作标记与兼容。只链接 T3 Code 验证过的技能目录和规则文件。
    home: Some(HomeDescriptor {
        dir_env_var: "GEMINI_HOME",
        default_rel_home: ".gemini",
        data_subdir: None,
        transcript_subdir: None,
        shared: &[
            "AGENTS.md",
            "GEMINI.md",
            "config/skills.json",
            "config/skills",
            "antigravity-cli/skills",
        ],
        isolated: &[
            "oauth_creds.json",
            "google_accounts.json",
            "antigravity-acp",
            "antigravity-cli/conversations",
        ],
        // agy 把所有登录放进同一个钥匙串条目、不分目录；只有当它认为自己在远程连接里才改用目录里的
        // 文件存凭据（T3 Code 的做法；agy 1.5.14 日志实测："Using file-based token storage because
        // SSH session detected"）。所以它的登录账号在登录和启动时都带这个变量，否则换了目录
        // （`--gemini_dir`）也还是同一个号。
        isolation_env: Some(("SSH_CONNECTION", "127.0.0.1 0 127.0.0.1 0")),
    }),
    install: InstallDescriptor {
        // Google 的终端 agent，二进制名 agy（2026-06 起取代个人版 Gemini CLI）。
        homepage: Some("https://github.com/google-antigravity/antigravity-cli"),
        methods: &[
            InstallMethod::new(SCRIPT, "curl -fsSL https://antigravity.google/cli/install.sh | bash", UNIX, Some("curl")),
            InstallMethod::new(SCRIPT, "irm https://antigravity.google/cli/install.ps1 | iex", WINDOWS, None),
        ],
        npm_package: None,
        pypi_package: None,
        self_update: None,
        wsl: None,
        missing_hint: Some("Install Antigravity CLI with: curl -fsSL https://antigravity.google/cli/install.sh | bash (macOS/Linux) or irm https://antigravity.google/cli/install.ps1 | iex (Windows)"),
    },
    provider_env: ProviderEnvDescriptor {
        // 只接 Gemini 类型：密钥账号用 `GEMINI_API_KEY`。两个都设时 agy 用 `GOOGLE_API_KEY`
        // （1.5.14 二进制里的提示："Both GOOGLE_API_KEY and GEMINI_API_KEY are set. Using
        // GOOGLE_API_KEY."），继承下来会盖掉托管密钥，所以清掉。
        conflict_vars: &[
            "GEMINI_API_KEY",
            "GOOGLE_API_KEY",
            "GEMINI_API_BASE",
            "GOOGLE_GEMINI_BASE_URL",
        ],
        telemetry_opt_out: &[],
        endpoint: EndpointPreference::Gemini,
        // agy CHANGELOG：Gemini API 直连时 "point `GOOGLE_GEMINI_BASE_URL` at a custom endpoint"。
        gemini_base_url_var: "GOOGLE_GEMINI_BASE_URL",
    },
    // `agy acp`：官方文档 antigravity.google/docs/cli/acp 的原生 ACP 服务端
    // （stdin/stdout JSON-RPC，复用交互 agy 的登录态，未登录时 `agy acp --login`）。
    acp: Some(AcpDescriptor {
        label: "Antigravity",
        program: AcpProgram::Native,
        args: &["acp"],
        requirement: "Antigravity CLI (native ACP, signed in)",
        env: &[],
        registry_id: Some("antigravity-acp"),
    }),
};

pub struct AntigravityAdapter {
    info: CliToolInfo,
    caps: CliToolCapabilities,
}

impl AntigravityAdapter {
    pub fn new() -> Self {
        Self {
            info: DESCRIPTOR.tool_info(),
            caps: CliToolCapabilities {
                // 只接 Gemini 类型供应商（见模块头）：登录账号 `--gemini_dir`，
                // 密钥账号 `GEMINI_API_KEY` + `--settings {"modelProvider":"gemini"}`。
                supports_provider: true,
                // --conversation <id>；id 来自 SessionStart hook 的 conversationId
                supports_resume: true,
                // 全局 `~/.gemini/config/mcp_config.json`，所有权收据合并（antigravity_mcp）
                supports_mcp: true,
                // agy 无 --append-system-prompt 类 flag：SessionStart hook 注入 systemMessage
                supports_system_prompt: true,
                // 工作空间启动：项目路径经 `--add-dir` 加进工作区
                supports_workspace: true,
                // 每会话 staging `.agents/hooks.json`（--add-dir 目录的 hooks 不要求信任，见
                // antigravity_hooks）；开关物化在 `<项目>/.ccpanes/.cache/antigravity-hooks.json`
                supports_project_hooks: true,
                supports_issued_session_id: false,
                supports_rpc: false,
                supports_structured_result: false,
                // --dangerously-skip-permissions（官方文档明确）
                supports_yolo: true,
                // CLI 侧前提已实测（-i 初始 prompt、hooks / OSC 7501 的一轮结束与等待输入、
                // conversationId 回报、--conversation 续接），但没在真实 CC-Panes 里走通
                // launch_task → worker 经 ccpanes MCP 回报 → leader 唤醒，先不放行（docs/122）
                supports_orchestrated_launch: false,
                // --effort，按选中模型收敛档位（见模块头）
                supports_effort_option: true,
                // --settings {"verbosity":"high"}（与密钥账号的 settings 合并成一个参数）
                supports_verbose_option: true,
                supports_max_turns_option: false,
                compatible_provider_types: vec!["gemini".into()],
            },
        }
    }
}

impl Default for AntigravityAdapter {
    fn default() -> Self {
        Self::new()
    }
}

impl CliToolAdapter for AntigravityAdapter {
    fn descriptor(&self) -> &'static CliDescriptor {
        &DESCRIPTOR
    }

    fn info(&self) -> &CliToolInfo {
        &self.info
    }

    fn capabilities(&self) -> &CliToolCapabilities {
        &self.caps
    }

    /// `~/.gemini/config/skills`（antigravity.google/docs/skills）。agy 不认目录环境变量。
    fn user_skills_dir(&self) -> Option<PathBuf> {
        crate::antigravity_mcp::gemini_dir(None).map(|dir| dir.join("config").join("skills"))
    }

    fn project_skill_roots(&self) -> &'static [&'static str] {
        &[".agents/skills"]
    }

    /// 全局 `~/.gemini/config/mcp_config.json`（1.5.22 `agy mcp list` 实测）。这份文件 CC-Panes
    /// 启动 agy 时也会写，按所有权收据扣掉我们自己的条目。
    fn user_mcp_config(&self, data_dir: &Path) -> Option<crate::discovery::UserMcpConfig> {
        crate::antigravity_mcp::user_mcp_config(data_dir)
    }

    /// SessionStart hook 的 `conversationId`；项目 hooks 只在本机同步（docs/122）。
    fn resume_id_strategy(&self) -> crate::ResumeIdStrategy {
        crate::ResumeIdStrategy::HookReport {
            runtimes: crate::ResumeIdRuntimes::LOCAL,
        }
    }

    /// docs/110：
    /// - MCP：全局 `<gemini 目录>/config/mcp_config.json`（agy 不读工作区文件），所有 agy 会话
    ///   共享；ccpanes 只经 ctl stdio 代理（launchId 来自各会话环境变量，文件不落身份 / token）；
    ///   远程只有 Streamable HTTP（`serverUrl`），请求头为字面值；隔离只能声明。
    /// - 技能（批 1）：每会话 staging 的 `--add-dir`；会话提示词经 staging 里的 SessionStart hook
    ///   注入（systemMessage）。WSL / SSH 只能裸启动。
    fn injection_profile(&self) -> crate::InjectionProfile {
        use crate::injection_profile::*;
        let mut profile = InjectionProfile::unsupported();
        profile.mcp = project_file_mcp(true, true, vec![]);
        profile.mcp.ccpanes = McpChannel::UserFile;
        profile.skills.mount = SkillMount::AddDir;
        // 不回退到会话提示词：本机的挂载（staging `--add-dir`）已经送达技能；WSL / SSH 的 agy 启动
        // 不经 adapter，收不到 SessionStart hook 注入的提示词，回退了也到不了（审阅 #11）。
        // 系统提示词 / hooks / 推理强度 / 多目录 / 详细输出都只在本机生效（docs/122）。
        profile.skills.prompt_fallback = false;
        profile
    }

    fn terminal_state(&self) -> Option<crate::TerminalStateProtocol> {
        Some(crate::TerminalStateProtocol {
            app: "antigravity",
            accepts_untagged: true,
        })
    }

    fn project_hooks(&self) -> Vec<crate::ProjectHookDefinition> {
        crate::antigravity_hooks::project_hook_definitions()
    }

    fn get_project_hook_statuses(
        &self,
        project_path: &std::path::Path,
    ) -> Result<Vec<crate::ProjectHookStatus>> {
        crate::antigravity_hooks::project_hook_statuses(project_path)
    }

    fn sync_project_hooks(
        &self,
        project_path: &std::path::Path,
        hook_binary_path: Option<&std::path::Path>,
        desired: &std::collections::HashMap<String, bool>,
    ) -> Result<()> {
        crate::antigravity_hooks::sync_project_hooks(project_path, hook_binary_path, desired)
    }

    fn cleanup_project_hooks(
        &self,
        project_path: &std::path::Path,
    ) -> Result<Vec<std::path::PathBuf>> {
        crate::antigravity_hooks::cleanup_project_hooks(project_path)
    }

    fn map_cc_pane_event(&self, event: &crate::CcPaneEvent) -> Option<crate::NativeHookBinding> {
        crate::antigravity_hooks::map_cc_pane_event(event)
    }

    fn unsupported_cc_pane_event_reason(&self, event: &crate::CcPaneEvent) -> Option<&'static str> {
        crate::antigravity_hooks::unsupported_cc_pane_event_reason(event)
    }

    fn render_cc_pane_tool_matcher(&self, matcher: &crate::ToolMatcher) -> Option<String> {
        Some(crate::antigravity_hooks::render_tool_matcher(matcher))
    }

    /// 系统提示词（本机经 staging hook 送达）、推理强度、多目录、详细输出只在本机生效：
    /// staging 与设置读取都在宿主侧（docs/122「运行时」），WSL / SSH 上报为已丢弃。
    fn launch_args(&self, input: &LaunchArgsInput<'_>) -> Result<LaunchArgs> {
        let local = input.runtime == LaunchRuntime::Local;
        // model 有意不消费：透传不受支持的值可能让启动直接失败（见模块头）
        let mut unsupported = vec![LaunchOption::Model, LaunchOption::MaxTurns];
        if !local {
            unsupported.extend([
                LaunchOption::SystemPrompt,
                LaunchOption::Verbose,
                LaunchOption::ProjectDir,
            ]);
        }

        // 供应商账号：登录账号换 `~/.gemini`，密钥账号打开 Gemini API 直连（见上）。
        // `--settings` 只能给一次：详细输出的 `verbosity` 与密钥账号的 `modelProvider` 合进同一份。
        let mut provider_args = antigravity_provider_args(input.provider);
        if input.runtime == LaunchRuntime::Ssh && !provider_args.is_empty() {
            // SSH 启动链只下发供应商环境变量，账号参数一直没有带过去
            provider_args.clear();
            unsupported.push(LaunchOption::ProviderSelection);
        }
        let mut args = merge_session_settings(
            provider_args,
            local && crate::verbose_from_options(input.adapter_options),
        );

        if let Some(resume_id) = input.resume_id.and_then(nonblank) {
            push_flag(&mut args, ANTIGRAVITY_RESUME_FLAG, resume_id);
        }
        if input.yolo_mode {
            args.push(ANTIGRAVITY_YOLO_FLAG.to_string());
        }
        let extra_args = extra_args_from_options(input.adapter_options);
        match effort_for_launch(input, &extra_args).filter(|_| local) {
            Some(level) => push_flag(&mut args, ANTIGRAVITY_EFFORT_FLAG, level),
            None => unsupported.push(LaunchOption::Effort),
        }
        // 多目录：工作空间启动时 cwd 是工作空间根，项目路径加进工作区（同 Claude）。
        if let Some(project_dir) = workspace_project_dir(input).filter(|_| local) {
            push_flag(&mut args, "--add-dir", project_dir);
        }
        for staging in &input.skill_mounts {
            push_flag(&mut args, "--add-dir", staging);
        }
        args.extend(extra_args);
        // 初始 prompt 必须走 --prompt-interactive：位置参数语义未文档化，而 -p 跑完即退
        if let Some(prompt) = input
            .initial_prompt
            .filter(|value| !value.trim().is_empty())
        {
            push_flag(&mut args, ANTIGRAVITY_INITIAL_PROMPT_FLAG, prompt);
        }
        Ok(LaunchArgs {
            args,
            env: Default::default(),
            dropped: input.dropped(&unsupported),
        })
    }

    fn build_command(&self, ctx: &CliAdapterContext) -> Result<CliCommandResult> {
        // 技能挂载（docs/110 批 1）：`--add-dir` 把目录加进工作区（antigravity.google/docs/cli/
        // reference），agy 读每个工作区根下的 `.agents/skills/<name>/`（docs/skills），故 staging
        // 里摆一份 `.agents/skills`。
        let layout = crate::skill_mounts::StagingLayout {
            cursor_plugin: false,
            agents_skills: true,
        };
        let staging = crate::skill_mounts::stage_session_skills(
            &ctx.data_dir,
            &ctx.session_id,
            &ctx.skill_mount_paths,
            layout,
        );
        // 生命周期 hooks：同一个 staging 根的 `.agents/hooks.json`（见 antigravity_hooks）。
        let staging = stage_session_hooks(ctx, staging);
        let mut input = LaunchArgsInput::local(ctx);
        input.skill_mounts = staging
            .iter()
            .map(|dir| dir.to_string_lossy().into_owned())
            .collect();
        input.selected_model = selected_model_for_launch(ctx);
        let args = build_launch_args(self, &ctx.session_id, &input)?.args;

        // MCP：agy 只读全局 `<gemini 目录>/config/mcp_config.json`（见模块头与 antigravity_mcp）。
        let mcp = crate::antigravity_mcp::sync_for_launch(ctx);

        let (command, args) = ctx.resolve_launch(ANTIGRAVITY_EXECUTABLE, args)?;

        info!(
            session_id = %ctx.session_id,
            command = %command,
            args = ?args,
            "antigravity: building command"
        );

        Ok(CliCommandResult {
            command,
            args,
            env_remove: Vec::new(),
            env_inject: {
                let mut env = mcp.env;
                env.extend(osc7501_env());
                env.extend(
                    explicit_launch_cwd(ctx)
                        .map(|cwd| (ANTIGRAVITY_LAUNCH_CWD_ENV.to_string(), cwd.to_string())),
                );
                env
            },
        })
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use serde_json::json;
    use std::collections::HashMap;

    pub(crate) fn context() -> CliAdapterContext {
        CliAdapterContext {
            session_id: "session-1".to_string(),
            project_path: "C:\\project".to_string(),
            workspace_path: None,
            provider: None,
            executable_override: Some("agy-test".to_string()),
            adapter_options: HashMap::new(),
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
            data_dir: std::env::temp_dir(),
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

    #[test]
    fn bare_launch_enters_interactive_tui_without_args() {
        let result = AntigravityAdapter::new().build_command(&context()).unwrap();

        assert_eq!(result.command, "agy-test");
        assert!(result.args.is_empty());
        // 只注入 OSC 7501 开关；开发者自己设过 AGY_CLI_OSC7501 时不覆盖（与其取值无关）
        assert_eq!(
            result.env_inject,
            osc7501_env().into_iter().collect::<HashMap<_, _>>(),
            "only the OSC 7501 terminal-status switch is injected"
        );
        assert!(result.env_remove.is_empty());
    }

    #[test]
    fn osc7501_switch_respects_a_user_value() {
        assert_eq!(
            osc7501_env_given(None),
            Some(("AGY_CLI_OSC7501".to_string(), "on".to_string()))
        );
        assert_eq!(osc7501_env_given(Some("off".into())), None);
    }

    /// 显式启动目录下发给 hook（resume 目录的第一退路）；没有显式目录时不下发。
    #[test]
    fn explicit_launch_cwd_is_passed_to_the_hook_env() {
        let mut ctx = context();
        ctx.adapter_options
            .insert(crate::LAUNCH_CWD_OPTION.to_string(), json!("/work/app/sub"));
        let result = AntigravityAdapter::new().build_command(&ctx).unwrap();
        assert_eq!(
            result
                .env_inject
                .get(ANTIGRAVITY_LAUNCH_CWD_ENV)
                .map(String::as_str),
            Some("/work/app/sub")
        );
        let result = AntigravityAdapter::new().build_command(&context()).unwrap();
        assert!(!result.env_inject.contains_key(ANTIGRAVITY_LAUNCH_CWD_ENV));
    }

    #[test]
    fn yolo_maps_to_dangerously_skip_permissions() {
        let mut ctx = context();
        ctx.yolo_mode = true;

        let result = AntigravityAdapter::new().build_command(&ctx).unwrap();

        assert_eq!(result.args, vec!["--dangerously-skip-permissions"]);
    }

    #[test]
    fn initial_prompt_uses_interactive_flag_not_headless_print() {
        let mut ctx = context();
        ctx.initial_prompt = Some("Inspect the issue".to_string());

        let result = AntigravityAdapter::new().build_command(&ctx).unwrap();

        assert_eq!(
            result.args,
            vec!["--prompt-interactive", "Inspect the issue"]
        );
        assert!(
            !result
                .args
                .iter()
                .any(|arg| arg == "-p" || arg == "--print"),
            "-p is headless print mode and exits after one turn"
        );
    }

    #[test]
    fn blank_initial_prompt_is_ignored() {
        let mut ctx = context();
        ctx.initial_prompt = Some("   ".to_string());

        let result = AntigravityAdapter::new().build_command(&ctx).unwrap();

        assert!(result.args.is_empty());
    }

    #[test]
    fn unsupported_inputs_are_ignored() {
        let mut ctx = context();
        ctx.adapter_options
            .insert("__ccpanesModelId".to_string(), json!("some-model"));
        ctx.adapter_options
            .insert("effort".to_string(), json!("default"));

        let result = AntigravityAdapter::new().build_command(&ctx).unwrap();

        assert!(result.args.is_empty());
        assert!(!result.env_inject.keys().any(|key| key != "AGY_CLI_OSC7501"));
    }

    #[test]
    fn resume_yolo_extra_args_and_prompt_keep_flag_order() {
        let mut ctx = context();
        ctx.resume_id = Some("conv-123".to_string());
        ctx.yolo_mode = true;
        ctx.initial_prompt = Some("continue".to_string());
        ctx.adapter_options
            .insert("extraArgs".to_string(), json!(["--sandbox"]));

        let result = AntigravityAdapter::new().build_command(&ctx).unwrap();

        assert_eq!(
            result.args,
            vec![
                "--conversation",
                "conv-123",
                "--dangerously-skip-permissions",
                "--sandbox",
                "--prompt-interactive",
                "continue"
            ]
        );
    }

    #[test]
    fn blank_resume_id_is_ignored() {
        let mut ctx = context();
        ctx.resume_id = Some("   ".to_string());

        let result = AntigravityAdapter::new().build_command(&ctx).unwrap();

        assert!(result.args.is_empty());
    }

    fn gemini_provider(config_dir: Option<&str>) -> crate::CliProvider {
        crate::CliProvider {
            id: "p-gemini".to_string(),
            name: "Gemini".to_string(),
            provider_type: "gemini".to_string(),
            api_key: config_dir.is_none().then(|| "AIza-test".to_string()),
            base_url: None,
            region: None,
            project_id: None,
            aws_profile: None,
            config_dir: config_dir.map(str::to_string),
            codex_wire_api: None,
            is_default: false,
            disable_telemetry: false,
        }
    }

    #[test]
    fn login_account_points_agy_at_its_directory_with_gemini_dir_flag() {
        let dir = tempfile::tempdir().unwrap();
        let account_dir = dir.path().to_string_lossy().into_owned();
        let mut ctx = context();
        ctx.provider = Some(gemini_provider(Some(&account_dir)));
        ctx.yolo_mode = true;

        let result = AntigravityAdapter::new().build_command(&ctx).unwrap();

        assert_eq!(
            result.args,
            vec![
                "--gemini_dir".to_string(),
                account_dir,
                "--dangerously-skip-permissions".to_string()
            ]
        );
    }

    /// 密钥账号：`GEMINI_API_KEY` 由通用环境变量层注入，适配器只打开 Gemini API 直连。
    #[test]
    fn key_account_switches_model_provider_to_gemini_for_this_session() {
        let mut ctx = context();
        ctx.provider = Some(gemini_provider(None));

        let result = AntigravityAdapter::new().build_command(&ctx).unwrap();

        assert_eq!(
            result.args,
            vec!["--settings", r#"{"modelProvider":"gemini"}"#]
        );
        assert!(!result.env_inject.keys().any(|key| key != "AGY_CLI_OSC7501"));
    }

    /// 默认登录（没有目录、没有密钥）：不加参数，用 agy 自己的登录。
    #[test]
    fn default_login_adds_no_args() {
        let mut provider = gemini_provider(None);
        provider.api_key = None;
        assert!(antigravity_provider_args(Some(&provider)).is_empty());
        assert!(antigravity_provider_args(None).is_empty());
    }

    #[test]
    fn effort_clamps_to_the_selected_models_levels() {
        let carbon = Some("Gemini 4 Carbon (Medium)");
        assert_eq!(antigravity_effort_for_model("low", carbon), Some("low"));
        assert_eq!(antigravity_effort_for_model("HIGH", carbon), Some("high"));
        assert_eq!(antigravity_effort_for_model("xhigh", carbon), Some("high"));
        assert_eq!(antigravity_effort_for_model("max", carbon), Some("high"));

        let neon = Some("Gemini 4 Neon (High)");
        assert_eq!(antigravity_effort_for_model("xhigh", neon), Some("xhigh"));
        assert_eq!(antigravity_effort_for_model("max", neon), Some("xhigh"));
        let hydrogen = Some("gemini-4-hydrogen-low");
        assert_eq!(antigravity_effort_for_model("max", hydrogen), Some("xhigh"));

        let claude = Some("Claude Opus 5.5 (Low)");
        assert_eq!(antigravity_effort_for_model("max", claude), Some("high"));

        // Orchestrator 没有档位变体：传了会让 agy 直接退出
        assert_eq!(
            antigravity_effort_for_model("high", Some("Orchestrator (Carbon)")),
            None
        );
        // 没选过模型：agy 默认 Carbon，low..high
        assert_eq!(antigravity_effort_for_model("max", None), Some("high"));
        assert_eq!(antigravity_effort_for_model("turbo", None), None);
        // 认不出的模型：不传
        assert_eq!(
            antigravity_effort_for_model("low", Some("Gemini 9 Quasar")),
            None
        );
    }

    fn login_provider_with_model(dir: &std::path::Path, model: &str) -> crate::CliProvider {
        let settings_dir = dir.join("antigravity-cli");
        std::fs::create_dir_all(&settings_dir).unwrap();
        std::fs::write(
            settings_dir.join("settings.json"),
            serde_json::to_string(&json!({ "model": model })).unwrap(),
        )
        .unwrap();
        gemini_provider(Some(&dir.to_string_lossy()))
    }

    #[test]
    fn effort_option_reads_the_selected_model_from_the_account_settings() {
        let dir = tempfile::tempdir().unwrap();
        let mut ctx = context();
        ctx.provider = Some(login_provider_with_model(
            dir.path(),
            "Gemini 4 Neon (High)",
        ));
        ctx.adapter_options
            .insert("effort".to_string(), json!("max"));

        let result = AntigravityAdapter::new().build_command(&ctx).unwrap();

        assert_eq!(
            &result.args[2..],
            &["--effort".to_string(), "xhigh".to_string()]
        );
    }

    #[test]
    fn effort_option_is_dropped_for_models_without_levels() {
        let dir = tempfile::tempdir().unwrap();
        let mut ctx = context();
        ctx.provider = Some(login_provider_with_model(
            dir.path(),
            "Orchestrator (Carbon)",
        ));
        ctx.adapter_options
            .insert("effort".to_string(), json!("high"));

        let result = AntigravityAdapter::new().build_command(&ctx).unwrap();

        assert!(!result.args.iter().any(|arg| arg == "--effort"));
    }

    fn effort_args(ctx: &CliAdapterContext) -> Vec<String> {
        let args = AntigravityAdapter::new().build_command(ctx).unwrap().args;
        match args.iter().position(|arg| arg == "--effort") {
            Some(index) => args[index..index + 2].to_vec(),
            None => Vec::new(),
        }
    }

    fn effort_ctx(provider: crate::CliProvider, effort: &str) -> CliAdapterContext {
        let mut ctx = context();
        ctx.provider = Some(provider);
        ctx.adapter_options
            .insert("effort".to_string(), json!(effort));
        ctx
    }

    /// 审阅 #4：认不出的模型不再按 low..high 猜（`-p` 下传错档位直接退出），不传 `--effort`。
    #[test]
    fn effort_is_omitted_for_unknown_models() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = effort_ctx(
            login_provider_with_model(dir.path(), "Gemini 9 Quasar (Preview)"),
            "low",
        );
        assert!(effort_args(&ctx).is_empty());
    }

    /// 设置文件读不了 / 解析失败 → 不传；文件不存在 = agy 用默认模型（Carbon，low..high）。
    #[test]
    fn effort_distinguishes_missing_unreadable_and_corrupt_settings() {
        let missing = tempfile::tempdir().unwrap();
        let ctx = effort_ctx(
            gemini_provider(Some(&missing.path().to_string_lossy())),
            "max",
        );
        assert_eq!(effort_args(&ctx), vec!["--effort", "high"]);

        let corrupt = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(corrupt.path().join("antigravity-cli")).unwrap();
        std::fs::write(
            corrupt.path().join("antigravity-cli/settings.json"),
            "{oops",
        )
        .unwrap();
        let ctx = effort_ctx(
            gemini_provider(Some(&corrupt.path().to_string_lossy())),
            "low",
        );
        assert!(effort_args(&ctx).is_empty());

        let unreadable = tempfile::tempdir().unwrap();
        // 目录冒充文件：read_to_string 报错（不是 NotFound）
        std::fs::create_dir_all(unreadable.path().join("antigravity-cli/settings.json")).unwrap();
        let ctx = effort_ctx(
            gemini_provider(Some(&unreadable.path().to_string_lossy())),
            "low",
        );
        assert!(effort_args(&ctx).is_empty());
    }

    /// extraArgs 里指定了模型：按它收敛，而不是按 agy 里选中的模型。
    #[test]
    fn effort_clamps_to_a_model_given_in_extra_args() {
        let dir = tempfile::tempdir().unwrap();
        let provider = login_provider_with_model(dir.path(), "Gemini 4 Carbon (Medium)");
        for extra in [
            json!(["--model", "gemini-4-neon-high"]),
            json!(["--model=gemini-4-neon-high"]),
            json!(["-m", "gemini-4-neon-high"]),
        ] {
            let mut ctx = effort_ctx(provider.clone(), "max");
            ctx.adapter_options
                .insert("extraArgs".to_string(), extra.clone());
            assert_eq!(effort_args(&ctx), vec!["--effort", "xhigh"], "{extra}");
        }
        let mut ctx = effort_ctx(provider, "high");
        ctx.adapter_options.insert(
            "extraArgs".to_string(),
            json!(["-m", "gemini-pro-orchestrator"]),
        );
        assert!(effort_args(&ctx).is_empty());
    }

    #[test]
    fn workspace_launch_adds_the_project_directory() {
        let mut ctx = context();
        ctx.workspace_path = Some("/ws".to_string());
        ctx.project_path = "/ws/app".to_string();

        let result = AntigravityAdapter::new().build_command(&ctx).unwrap();

        assert_eq!(result.args, vec!["--add-dir", "/ws/app"]);
    }

    #[test]
    fn workspace_launch_in_the_project_directory_adds_nothing() {
        let mut ctx = context();
        ctx.workspace_path = Some("/ws".to_string());
        ctx.project_path = "/ws".to_string();

        let result = AntigravityAdapter::new().build_command(&ctx).unwrap();

        assert!(result.args.is_empty());
    }

    #[test]
    fn project_hooks_are_staged_per_session_through_add_dir() {
        let project = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let adapter = AntigravityAdapter::new();
        adapter
            .sync_project_hooks(
                project.path(),
                Some(std::path::Path::new("/opt/cc-panes-cli-hook")),
                &HashMap::new(),
            )
            .unwrap();
        let mut ctx = context();
        ctx.project_path = project.path().to_string_lossy().into_owned();
        ctx.data_dir = data.path().to_path_buf();
        ctx.adapter_options.insert(
            crate::HOOK_BINARY_OPTION.to_string(),
            json!("/opt/cc-panes-cli-hook"),
        );
        ctx.adapter_options.insert(
            crate::PROJECT_HOOKS_SYNC_OPTION.to_string(),
            json!("synced"),
        );

        let result = adapter.build_command(&ctx).unwrap();

        let staging = data.path().join("skill-staging").join("session-1");
        assert_eq!(
            result.args,
            vec![
                "--add-dir".to_string(),
                staging.to_string_lossy().into_owned()
            ]
        );
        let staged: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(staging.join(".agents/hooks.json")).unwrap(),
        )
        .unwrap();
        assert!(staged["cc-panes-session-inject"]["SessionStart"].is_array());
        assert!(staged["cc-panes-state-turn-end"]["Stop"].is_array());
        // 项目里只有 CC-Panes 自己的缓存目录，不写 `.agents/`
        assert!(!project.path().join(".agents").exists());
    }

    fn all_hooks(enabled: bool) -> HashMap<String, bool> {
        crate::antigravity_hooks::project_hook_definitions()
            .into_iter()
            .map(|def| (def.name, enabled))
            .collect()
    }

    /// 审阅 #1：工作空间（启动目录）显式全关、项目自己全开 → 这次会话一个项目 hook 都不装，
    /// 不能退回项目目录的旧缓存。
    #[test]
    fn workspace_all_off_does_not_fall_back_to_the_project_cache() {
        let workspace = tempfile::tempdir().unwrap();
        let project = workspace.path().join("app");
        std::fs::create_dir_all(&project).unwrap();
        let data = tempfile::tempdir().unwrap();
        let adapter = AntigravityAdapter::new();
        let binary = std::path::Path::new("/opt/cc-panes-cli-hook");
        adapter
            .sync_project_hooks(&project, Some(binary), &all_hooks(true))
            .unwrap();
        adapter
            .sync_project_hooks(workspace.path(), None, &all_hooks(false))
            .unwrap();
        let mut ctx = context();
        ctx.workspace_path = Some(workspace.path().to_string_lossy().into_owned());
        ctx.project_path = project.to_string_lossy().into_owned();
        ctx.data_dir = data.path().to_path_buf();
        ctx.adapter_options
            .insert(crate::HOOK_BINARY_OPTION.to_string(), json!(binary));

        let result = adapter.build_command(&ctx).unwrap();

        let staging = data.path().join("skill-staging").join("session-1");
        assert!(
            !staging.join(".agents/hooks.json").exists(),
            "explicit all-off in the launch dir must win over the project cache"
        );
        assert_eq!(
            result.args,
            vec!["--add-dir".to_string(), ctx.project_path.clone()]
        );
    }

    /// 构建会话时登记启动目录（工作空间根），卸载清理能找到它。
    #[test]
    fn launch_dir_cache_is_recorded_for_uninstall() {
        let workspace = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let adapter = AntigravityAdapter::new();
        adapter
            .sync_project_hooks(workspace.path(), None, &all_hooks(false))
            .unwrap();
        let mut ctx = context();
        ctx.workspace_path = Some(workspace.path().to_string_lossy().into_owned());
        ctx.project_path = workspace.path().to_string_lossy().into_owned();
        ctx.data_dir = data.path().to_path_buf();

        adapter.build_command(&ctx).unwrap();

        let (removed, _) = crate::antigravity_hooks::cleanup_recorded_hook_caches(data.path());
        assert_eq!(
            removed,
            vec![crate::antigravity_hooks::project_hooks_cache_path(
                workspace.path()
            )]
        );
    }

    /// 启动时同步失败 / 被启动档跳过：启动目录里的旧缓存不再生效。
    #[test]
    fn failed_or_skipped_launch_sync_does_not_read_a_stale_cache() {
        for outcome in ["failed", "skipped"] {
            let project = tempfile::tempdir().unwrap();
            let data = tempfile::tempdir().unwrap();
            let adapter = AntigravityAdapter::new();
            adapter
                .sync_project_hooks(project.path(), None, &all_hooks(true))
                .unwrap();
            let mut ctx = context();
            ctx.project_path = project.path().to_string_lossy().into_owned();
            ctx.data_dir = data.path().to_path_buf();
            ctx.adapter_options.insert(
                crate::HOOK_BINARY_OPTION.to_string(),
                json!("/opt/cc-panes-cli-hook"),
            );
            ctx.adapter_options
                .insert(crate::PROJECT_HOOKS_SYNC_OPTION.to_string(), json!(outcome));

            let result = adapter.build_command(&ctx).unwrap();

            assert!(result.args.is_empty(), "{outcome}: {:?}", result.args);
        }
    }

    /// 缓存只存开关；hook 命令按本次启动的 cli-hook 路径现生成（升级 / 搬家后不会指向旧路径）。
    #[test]
    fn hook_commands_come_from_the_current_install_not_the_cache() {
        let project = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let adapter = AntigravityAdapter::new();
        adapter
            .sync_project_hooks(
                project.path(),
                Some(std::path::Path::new("/old/install/cc-panes-cli-hook")),
                &all_hooks(true),
            )
            .unwrap();
        let cache = std::fs::read_to_string(crate::antigravity_hooks::project_hooks_cache_path(
            project.path(),
        ))
        .unwrap();
        assert!(!cache.contains("/old/install"), "cache keeps toggles only");
        let mut ctx = context();
        ctx.project_path = project.path().to_string_lossy().into_owned();
        ctx.data_dir = data.path().to_path_buf();
        ctx.adapter_options.insert(
            crate::HOOK_BINARY_OPTION.to_string(),
            json!("/new/install/cc-panes-cli-hook"),
        );

        adapter.build_command(&ctx).unwrap();

        let staged = std::fs::read_to_string(
            data.path()
                .join("skill-staging/session-1/.agents/hooks.json"),
        )
        .unwrap();
        assert!(staged.contains("/new/install/cc-panes-cli-hook"));
        assert!(!staged.contains("/old/install"));
    }

    #[test]
    fn system_prompt_is_injected_by_a_session_start_hook_in_the_staging() {
        let data = tempfile::tempdir().unwrap();
        let mut ctx = context();
        ctx.data_dir = data.path().to_path_buf();
        ctx.append_system_prompt = Some("Follow the repository instructions".to_string());

        let result = AntigravityAdapter::new().build_command(&ctx).unwrap();

        let staging = data.path().join("skill-staging").join("session-1");
        assert_eq!(
            result.args,
            vec![
                "--add-dir".to_string(),
                staging.to_string_lossy().into_owned()
            ]
        );
        let hooks: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(staging.join(".agents/hooks.json")).unwrap(),
        )
        .unwrap();
        assert!(
            hooks["cc-panes-system-prompt"]["SessionStart"][0]["command"]
                .as_str()
                .unwrap()
                .contains("system-prompt.json")
        );
        let output: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(staging.join(".ccpanes/system-prompt.json")).unwrap(),
        )
        .unwrap();
        let message = output["injectSteps"][0]["systemMessage"]["systemMessage"]
            .as_str()
            .unwrap();
        // 前言说明来源（CC-Panes 里用户配置的项目上下文），原文完整保留在后面
        assert!(message.starts_with(crate::antigravity_hooks::SYSTEM_PROMPT_PREFACE));
        assert!(message.ends_with("\n\nFollow the repository instructions"));
    }

    #[test]
    fn verbose_sets_verbosity_high_through_session_settings() {
        let mut ctx = context();
        ctx.adapter_options
            .insert("verbose".to_string(), json!(true));

        let result = AntigravityAdapter::new().build_command(&ctx).unwrap();

        assert_eq!(result.args, vec!["--settings", r#"{"verbosity":"high"}"#]);
    }

    /// 密钥账号 + 详细输出：只能有一个 `--settings`，两个键并在一起。
    #[test]
    fn verbose_merges_into_the_key_account_settings() {
        let mut ctx = context();
        ctx.provider = Some(gemini_provider(None));
        ctx.adapter_options
            .insert("verbose".to_string(), json!(true));

        let result = AntigravityAdapter::new().build_command(&ctx).unwrap();

        assert_eq!(
            result
                .args
                .iter()
                .filter(|arg| *arg == "--settings")
                .count(),
            1
        );
        let settings: serde_json::Value = serde_json::from_str(&result.args[1]).unwrap();
        assert_eq!(
            settings,
            json!({"modelProvider": "gemini", "verbosity": "high"})
        );
    }

    #[test]
    fn verbose_false_adds_nothing() {
        let mut ctx = context();
        ctx.adapter_options
            .insert("verbose".to_string(), json!(false));

        let result = AntigravityAdapter::new().build_command(&ctx).unwrap();

        assert!(result.args.is_empty());
    }

    #[test]
    fn capabilities_match_v1_integration_surface() {
        let adapter = AntigravityAdapter::new();
        let info = adapter.info();
        assert_eq!(info.id, "antigravity");
        assert_eq!(info.display_name, "Antigravity");
        assert_eq!(info.executable, "agy");
        assert_eq!(info.version_args, vec!["--version".to_string()]);

        let caps = adapter.capabilities();
        assert!(caps.supports_yolo);
        assert!(caps.supports_provider);
        assert!(caps.supports_resume);
        // 全局 `~/.gemini/config/mcp_config.json` 注入
        assert!(caps.supports_mcp);
        assert!(caps.supports_system_prompt);
        assert!(caps.supports_workspace);
        assert!(caps.supports_project_hooks);
        assert!(!caps.supports_issued_session_id);
        assert!(!caps.supports_rpc);
        assert!(!caps.supports_structured_result);
        assert!(!caps.supports_orchestrated_launch);
        assert!(caps.supports_effort_option);
        assert!(caps.supports_verbose_option);
        assert!(!caps.supports_max_turns_option);
        assert_eq!(caps.compatible_provider_types, vec!["gemini".to_string()]);
        // 拿到了 ccpanes MCP（全局文件 + ctl 代理），可以回报结果
        assert!(adapter.can_report_task_result());
        assert!(adapter.global_skills_dir().is_none());
    }
}
