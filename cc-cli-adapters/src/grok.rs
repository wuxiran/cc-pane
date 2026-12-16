//! xAI Grok CLI（Grok Build）适配器
//!
//! 实机核对（grok 0.2.101）：
//! - resume：`--resume <id>`；新会话可用 `--session-id <uuid>` 预发确定性 id（同 Claude 模式，
//!   无需 Codex 那套 OSC 标题捕获）。`--session-id` 只用于新会话，与 `--resume` 互斥。
//! - YOLO：`--always-approve`；系统提示词追加：`--rules <RULES>`；初始 prompt 为位置参数。
//! - 模型：`-m, --model <MODEL>`。
//! - per-launch 参数：`--reasoning-effort <EFFORT>`（别名 `--effort`）、`--max-turns <N>`。
//!   **effort 取值枚举未知**：`--help` 未列 possible values，实测传非法值不被 clap 拒绝，
//!   故按自由字符串透传档位名；若日后发现 Grok 只认某个子集，在此收窄。
//!   verbose **无对应 flag**（`--debug`/`--debug-file` 是写日志，语义不同），不映射。
//! - 未映射但存在的能力（按需再接）：`--permission-mode`（六档，比 YOLO 二元更细）、
//!   `--no-plan`（禁用 plan mode）、`-w/--worktree`（原生 worktree）、`--fork-session`。
//! - MCP：无 `--mcp-config` / `-c key=val` 之类 per-launch override（`-c` 是 `--continue`）。
//!   docs/110 批 2 起写**项目级** `.grok/config.toml` 的 `[mcp_servers.<name>]`（收据驱动，见
//!   [`crate::project_mcp`]）：Grok 从 cwd 走到 git 根读每个 `.grok/config.toml`，并在
//!   `url`/`headers`/`env`/`args` 里展开 `${VAR}`（docs.x.ai/build/features/mcp-servers），所以
//!   ccpanes 的端口 / token / launchId 都写成占位符，真实值走本会话环境变量——文件里没有秘密，
//!   并发会话也各带各的身份。`.mcp.json` 等 compat 来源优先级低于 config.toml，故选它。
//!   此前写进用户级 `~/.grok/config.toml` 的旧条目首次启动时清掉（`migrate_legacy_user_mcp`）。
//!
//! 实机核对（grok 1.0.92，2026-12）：
//! - 顶层（交互界面）**不再认 `--plugin-dir`**：`grok --plugin-dir <dir>` 直接 clap 报
//!   `unexpected argument '--plugin-dir' found`。它只剩在 `grok agent`（「Run Grok without the
//!   interactive UI」，ACP stdio / headless / serve）上，而且 leader 模式下忽略。
//! - 交互入口没有任何按进程的技能通道：`GROK_CONFIG` / `GROK_CONFIG_PATH` 覆盖层只放行
//!   `models` / `features` / `toolset` / `shell_environment_policy`，「cannot … add a discovery
//!   source」，`[skills] paths` / `[plugins] paths` 都会被丢掉；换 `GROK_HOME` 会丢登录与会话。
//! - 它会发现 `<cwd 到仓库根>/.grok|.agents|.claude|.cursor/skills/` 里的技能（符号链接的技能
//!   目录会跟随；项目技能要文件夹信任，与项目 `.grok/config.toml` 的 MCP 同一道门）。
//! - 所以技能按版本分流（[`GrokSkillChannel`]）：探测顶层 `--help`，列了 `--plugin-dir` 的旧版照旧传；
//!   否则逐个链接进**已登记的**启动目录的 `.grok/skills/<name>`（收据 + exclude + 会话租约，
//!   [`crate::project_skills`]），写不了时推「Grok 这个版本无法按会话挂技能」启动提示。
//! - `--always-approve`、`-r/--resume`、`-s/--session-id`、`-m/--model`、`--rules`、
//!   `--reasoning-effort`、`--max-turns` 在 1.0.92 顶层 `--help` 里都还在；MCP 仍读项目
//!   `.grok/config.toml`（`grok inspect` 实测列出 `${VAR}` 形式的条目）。

use crate::descriptor::{
    AcpDescriptor, AcpProgram, CliDescriptor, EndpointPreference, HomeDescriptor,
    InstallDescriptor, InstallMethod, ProviderEnvDescriptor, WslInstall, ANY_OS, GEMINI_API_BASE,
    SCRIPT, UNIX, WINDOWS,
};
use crate::launch_args::{
    build_launch_args, nonblank, push_flag, push_model, LaunchArgs, LaunchArgsInput, LaunchOption,
    LaunchRuntime,
};
use crate::{
    CcPaneEvent, CliAdapterContext, CliCommandResult, CliToolAdapter, CliToolCapabilities,
    CliToolInfo, NativeHookBinding, ToolKind, ToolMatcher,
};
use anyhow::{Context, Result};
use std::collections::{BTreeMap, HashMap};
use std::env;
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime};
use toml_edit::{DocumentMut, Item};
use tracing::{info, warn};

const CC_PANE_EVENT_UNSUPPORTED: &str =
    "Grok CLI does not expose a confirmed native hook for this event yet.";

/// Grok 屏幕模式覆盖环境变量（0.2.101 二进制取证：字符串紧邻
/// "Reopening session in X mode"）。与 `--fullscreen`/`--minimal` flag 不同，
/// env 逐进程生效、**不 sticky**——不会把 `screen_mode` 写回用户全局 config.toml。
const GROK_SCREEN_MODE_ENV: &str = "GROK_SCREEN_MODE";

/// `adapterOptions.screenMode` → 屏幕模式。缺省 / 非法值 → `fullscreen`；
/// `inherit` = 不注入（尊重用户自己的环境变量与全局 `[ui] screen_mode` 配置）。
fn screen_mode_from_options(options: &HashMap<String, serde_json::Value>) -> String {
    options
        .get("screenMode")
        .and_then(serde_json::Value::as_str)
        .map(|value| value.trim().to_ascii_lowercase())
        .filter(|value| matches!(value.as_str(), "fullscreen" | "minimal" | "inherit"))
        .unwrap_or_else(|| "fullscreen".to_string())
}

/// 技能挂载根经什么通道进 Grok 的交互会话（按安装的 Grok 能力分流，见模块头）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GrokSkillChannel {
    /// 旧版：顶层 `--plugin-dir <root>`（可重复，挂载根本身是 Claude 插件布局）。
    PluginDirFlag,
    /// 1.0.x：顶层没有 `--plugin-dir`，链接进已登记启动目录的 `.grok/skills/<name>`。
    ProjectSkillLinks,
}

/// 顶层 `--help` 探测的超时：卡住就当探测失败（按新版处理，至少保证会话能起来）。
const HELP_PROBE_TIMEOUT: Duration = Duration::from_secs(5);

/// 顶层 `--help` 是否列出 `--plugin-dir`。1.0.92 的顶层帮助只列子命令名，`grok agent` 的
/// `--plugin-dir` 不会出现在这里，所以子串判断不会误中。
fn help_lists_top_level_plugin_dir(help: &str) -> bool {
    help.contains("--plugin-dir")
}

/// 探测结果 → 通道。探测失败（`None`）按新版处理：宁可这次没技能，也不能让 clap 拒掉整个启动。
fn skill_channel_from_probe(top_level_plugin_dir: Option<bool>) -> GrokSkillChannel {
    if top_level_plugin_dir == Some(true) {
        GrokSkillChannel::PluginDirFlag
    } else {
        GrokSkillChannel::ProjectSkillLinks
    }
}

/// 跑 `<command> <prefix_args…> --help`，返回 stdout；失败 / 超时返回 None。
fn run_help_probe(command: &str, prefix_args: &[String]) -> Option<String> {
    use std::io::Read;
    use std::process::{Command, Stdio};

    let mut cmd = Command::new(command);
    cmd.args(prefix_args)
        .arg("--help")
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = cmd.spawn().ok()?;
    let mut stdout = child.stdout.take()?;
    // 线程创建失败（如 Windows 提交额度耗尽）时不 panic，按探测失败处理（clippy.toml / issue #64）。
    let reader = match std::thread::Builder::new()
        .name("grok-help-probe".into())
        .spawn(move || {
            let mut text = String::new();
            let _ = stdout.read_to_string(&mut text);
            text
        }) {
        Ok(handle) => handle,
        Err(_) => {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
    };
    let deadline = Instant::now() + HELP_PROBE_TIMEOUT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    };
    let text = reader.join().ok()?;
    (status.success() && !text.trim().is_empty()).then_some(text)
}

/// 顶层是否认 `--plugin-dir`。按（可执行文件, mtime）进程内缓存：升级 Grok 后会重新探测。
fn top_level_plugin_dir_supported(command: &str, prefix_args: &[String]) -> Option<bool> {
    type Key = (String, Vec<String>, Option<SystemTime>);
    static CACHE: OnceLock<Mutex<HashMap<Key, Option<bool>>>> = OnceLock::new();
    let mtime = fs::metadata(command).and_then(|meta| meta.modified()).ok();
    let key = (command.to_string(), prefix_args.to_vec(), mtime);
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(hit) = cache
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .get(&key)
    {
        return *hit;
    }
    let probed = run_help_probe(command, prefix_args)
        .as_deref()
        .map(help_lists_top_level_plugin_dir);
    info!(command, top_level_plugin_dir = ?probed, "grok: probed top-level --help for --plugin-dir");
    cache
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .insert(key, probed);
    probed
}

/// 静态知识（docs/124 descriptor 组）。
pub(crate) const DESCRIPTOR: CliDescriptor = CliDescriptor {
    id: "grok",
    display_name: "Grok CLI",
    product_name: "Grok",
    short_name: "Grok",
    executable: "grok",
    always_auto_approves: false,
    // `GROK_HOME` 替换 `~/.grok`。程序本体在默认目录的 `bin/` 下，不链接也不搬。
    home: Some(HomeDescriptor {
        dir_env_var: "GROK_HOME",
        default_rel_home: ".grok",
        data_subdir: None,
        transcript_subdir: None,
        shared: &[
            "config.toml",
            "AGENTS.md",
            "skills",
            "rules",
            "agents",
            "hooks",
        ],
        isolated: &["auth.json", "sessions", "bin"],
        isolation_env: None,
    }),
    install: InstallDescriptor {
        // xAI 官方包是 `@xai-official/grok`（npm 维护者 xai-security <security@x.ai>）；
        // `@vibe-kit/grok-cli` 是同样提供 `grok` 命令的第三方项目，不是本适配器接的 Grok Build。
        homepage: Some("https://docs.x.ai/build/overview"),
        methods: &[
            InstallMethod::new(
                SCRIPT,
                "curl -fsSL https://x.ai/cli/install.sh | bash",
                UNIX,
                Some("curl"),
            ),
            InstallMethod::new(
                SCRIPT,
                "irm https://x.ai/cli/install.ps1 | iex",
                WINDOWS,
                None,
            ),
            InstallMethod::new(
                "npm",
                "npm install -g @xai-official/grok",
                ANY_OS,
                Some("npm"),
            ),
        ],
        npm_package: Some("@xai-official/grok"),
        pypi_package: None,
        self_update: None,
        wsl: Some(WslInstall::Npm),
        missing_hint: None,
    },
    provider_env: ProviderEnvDescriptor {
        conflict_vars: &[
            "XAI_API_KEY",
            "XAI_BASE_URL",
            "GROK_MODELS_BASE_URL",
            "GROK_CLI_CHAT_PROXY_BASE_URL",
        ],
        telemetry_opt_out: &[
            ("GROK_TELEMETRY_ENABLED", "false"),
            ("DISABLE_TELEMETRY", "1"),
            ("DISABLE_ERROR_REPORTING", "1"),
        ],
        endpoint: EndpointPreference::Chat,
        gemini_base_url_var: GEMINI_API_BASE,
    },
    acp: Some(AcpDescriptor {
        label: "Grok Build",
        program: AcpProgram::Native,
        args: &["agent", "stdio"],
        requirement: "xAI Grok CLI (native ACP)",
        env: &[],
        registry_id: Some("grok-build"),
    }),
};

pub struct GrokAdapter {
    info: CliToolInfo,
    caps: CliToolCapabilities,
}

impl GrokAdapter {
    pub fn new() -> Self {
        Self {
            info: DESCRIPTOR.tool_info(),
            caps: CliToolCapabilities {
                supports_provider: true,
                supports_resume: true,
                supports_mcp: true,
                // `--rules <RULES>`：追加到 system prompt（实机 --help 确认）
                supports_system_prompt: true,
                supports_workspace: false,
                supports_project_hooks: false,
                supports_issued_session_id: true,
                supports_rpc: false,
                supports_structured_result: false,
                supports_yolo: true,
                supports_orchestrated_launch: true,
                // `--reasoning-effort` / `--max-turns` 实机确认存在；
                // verbose 无对应 flag（`--debug` 是写日志，语义不同）
                supports_effort_option: true,
                supports_verbose_option: false,
                supports_max_turns_option: true,
                compatible_provider_types: vec!["grok".into()],
            },
        }
    }

    /// Grok 主目录：尊重用户自定义 `$GROK_HOME`，否则 `~/.grok`。
    fn real_grok_home() -> Option<PathBuf> {
        env::var_os("GROK_HOME")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .or_else(|| dirs::home_dir().map(|home| home.join(".grok")))
    }

    fn user_config_path() -> Option<PathBuf> {
        Self::real_grok_home().map(|home| home.join("config.toml"))
    }

    /// 判断 URL 是否具备 CC-Panes ccpanes MCP 签名：loopback host + `/mcp` 路径 + `token=` query。
    /// 只有匹配签名的 entry 才视为 CC-Panes 所有，允许更新/清除；用户手工配置的同名
    /// entry（签名不符）一律保留不动。
    fn is_ccpanes_mcp_url(url: &str) -> bool {
        let Some(after_scheme) = url
            .strip_prefix("http://")
            .or_else(|| url.strip_prefix("https://"))
        else {
            return false;
        };

        let authority_end = after_scheme
            .find(['/', '?', '#'])
            .unwrap_or(after_scheme.len());
        let authority = after_scheme[..authority_end]
            .rsplit('@')
            .next()
            .unwrap_or_default();
        let host = if let Some(rest) = authority.strip_prefix('[') {
            rest.split(']').next().unwrap_or_default()
        } else {
            authority.split(':').next().unwrap_or_default()
        };
        let host = host.to_ascii_lowercase();
        if host != "localhost" && host != "127.0.0.1" && host != "::1" {
            return false;
        }

        let path_and_after = &after_scheme[authority_end..];
        let path = path_and_after.split(['?', '#']).next().unwrap_or_default();
        if !path.starts_with("/mcp") {
            return false;
        }

        let query = path_and_after
            .split_once('?')
            .map(|(_, query)| query.split('#').next().unwrap_or_default())
            .unwrap_or_default();
        query
            .split('&')
            .filter(|part| !part.is_empty())
            .any(|part| part.split('=').next() == Some("token"))
    }

    /// entry 是否由 CC-Panes 管理（URL 匹配 ccpanes 签名）。
    fn is_ccpanes_managed_entry(server: &Item) -> bool {
        server
            .get("url")
            .and_then(Item::as_str)
            .map(Self::is_ccpanes_mcp_url)
            .unwrap_or(false)
    }

    /// 一次性迁移（docs/110 批 2）：清掉以前写进用户级 config.toml 的条目——签名匹配的
    /// `ccpanes`，以及与本次共享 MCP 同名、且只剩我们当年写的 `url` + `enabled` 两个键的条目。
    /// 完成后在数据目录落标记，之后不再碰用户级文件。
    fn migrate_legacy_user_mcp(ctx: &CliAdapterContext) {
        if ctx.skip_mcp {
            return;
        }
        let marker = ctx
            .data_dir
            .join("cli-adapters")
            .join("grok")
            .join("user-mcp-migrated-v1");
        if marker.exists() {
            return;
        }
        let Some(path) = Self::user_config_path() else {
            return;
        };
        match Self::remove_legacy_entries_at(&path, &ctx.shared_mcp_urls, Some(&ctx.data_dir)) {
            Ok(changed) => {
                if changed {
                    info!(config = %path.display(), "grok: removed legacy user-level MCP entries");
                }
                let _ = fs::create_dir_all(marker.parent().unwrap_or(&ctx.data_dir));
                let _ = fs::write(&marker, b"1\n");
            }
            Err(error) => warn!(%error, "grok: failed to migrate legacy user-level MCP entries"),
        }
    }

    fn remove_legacy_entries_at(
        path: &Path,
        shared: &HashMap<String, String>,
        data_dir: Option<&Path>,
    ) -> Result<bool> {
        if !path.exists() {
            return Ok(false);
        }
        let original = fs::read_to_string(path)
            .with_context(|| format!("failed to read Grok config {}", path.display()))?;
        let mut document = original
            .parse::<DocumentMut>()
            .with_context(|| format!("failed to parse Grok config {}", path.display()))?;
        let Some(servers) = document
            .get_mut("mcp_servers")
            .and_then(Item::as_table_like_mut)
        else {
            return Ok(false);
        };
        let mut stale: Vec<String> = Vec::new();
        if servers
            .get("ccpanes")
            .is_some_and(Self::is_ccpanes_managed_entry)
        {
            stale.push("ccpanes".to_string());
        }
        for (name, url) in shared {
            let ours = servers
                .get(name)
                .and_then(Item::as_table_like)
                .is_some_and(|entry| {
                    entry.len() == 2
                        && entry.get("url").and_then(Item::as_str) == Some(url.as_str())
                        && entry.get("enabled").and_then(Item::as_bool) == Some(true)
                });
            if ours {
                stale.push(name.clone());
            }
        }
        if stale.is_empty() {
            return Ok(false);
        }
        let mut orphaned_comments = Vec::new();
        for name in &stale {
            if let Some(Item::Table(table)) = servers.remove(name) {
                // 用户写在被删表头上方的注释属于这张表的 decor，删表会把它一起带走
                let prefix = table.decor().prefix().and_then(|raw| raw.as_str());
                if let Some(prefix) = prefix.filter(|text| text.contains('#')) {
                    orphaned_comments.push((table.position(), prefix.to_string()));
                }
            }
        }
        for (position, comment) in orphaned_comments {
            reattach_comment(&mut document, position, &comment);
        }
        let backup = Self::sibling_path_with_suffix(path, ".bak");
        if let Err(error) = crate::config_backup::back_up_once(path, &backup, data_dir) {
            warn!(%error, "grok: failed to back up user config before migration");
        }
        crate::fs_atomic::write_atomic(path, document.to_string())?;
        Ok(true)
    }

    fn remove_ccpanes_entry_at(path: &Path) -> Result<bool> {
        if !path.exists() {
            return Ok(false);
        }
        let original = fs::read_to_string(path)
            .with_context(|| format!("failed to read Grok config {}", path.display()))?;
        let mut document = original
            .parse::<DocumentMut>()
            .with_context(|| format!("failed to parse Grok config {}", path.display()))?;

        let managed = document
            .get("mcp_servers")
            .and_then(|servers| servers.get("ccpanes"))
            .map(Self::is_ccpanes_managed_entry)
            .unwrap_or(false);
        if !managed {
            return Ok(false);
        }

        if let Some(servers) = document
            .get_mut("mcp_servers")
            .and_then(Item::as_table_like_mut)
        {
            servers.remove("ccpanes");
        }
        crate::fs_atomic::write_atomic(path, document.to_string())?;
        Ok(true)
    }

    fn sibling_path_with_suffix(path: &Path, suffix: &str) -> PathBuf {
        let mut file_name = path
            .file_name()
            .unwrap_or_else(|| OsStr::new("config.toml"))
            .to_os_string();
        file_name.push(suffix);
        path.with_file_name(file_name)
    }

    /// 本次技能走哪个通道。没有可挂的技能时不探测（不白跑一次 `grok --help`）。
    fn skill_channel_for(ctx: &CliAdapterContext) -> GrokSkillChannel {
        if !ctx
            .skill_mount_paths
            .iter()
            .any(|path| Path::new(path).is_dir())
        {
            return GrokSkillChannel::ProjectSkillLinks;
        }
        let probed = ctx
            .resolve_launch("grok", Vec::new())
            .ok()
            .and_then(|(command, prefix)| top_level_plugin_dir_supported(&command, &prefix));
        skill_channel_from_probe(probed)
    }

    /// 1.0.x：把挂载根里的技能链接进启动目录的 `.grok/skills/<name>`。只写已登记的项目 /
    /// 工作空间根（与项目 MCP 同一套判定：不写 `$HOME`、`/`、未登记目录）；写不了或一个都没
    /// 链上时推启动提示。会话结束由终端服务的 `project_skills::release_session` 按租约收掉。
    fn link_project_skills(ctx: &CliAdapterContext) {
        if crate::skill_mounts::mount_skill_dirs(&ctx.skill_mount_paths).is_empty() {
            return;
        }
        let dir = ctx.launch_dir();
        let notice = |reason: &'static str, detail: &str| {
            warn!(session_id = %ctx.session_id, dir, reason, "grok: CC-Panes skills not mounted");
            crate::launch_notices::push(
                &ctx.session_id,
                crate::launch_notices::LaunchNotice {
                    kind: crate::launch_notices::SKILLS_NOT_MOUNTED,
                    reason,
                    message: format!(
                        "Grok 这个版本无法按会话挂技能：{detail}，这次没挂 CC-Panes 技能（{dir}）"
                    ),
                },
            );
        };
        if dir.is_empty() {
            notice("launchDirNotRegistered", "没有启动目录");
            return;
        }
        if let Err(reason) = crate::project_mcp::project_file_allowed(
            ctx,
            &crate::project_mcp_dialects::GROK,
            Path::new(dir),
        ) {
            notice(reason, "启动目录不是项目或工作空间根目录");
            return;
        }
        let outcome = crate::project_skills::sync_for_launch(
            "grok",
            &ctx.data_dir,
            &ctx.session_id,
            Path::new(dir),
            &ctx.skill_mount_paths,
        );
        if outcome.linked.is_empty() {
            notice("linkFailed", "没能链接进启动目录的 .grok/skills");
        } else if !outcome.skipped.is_empty() {
            warn!(
                session_id = %ctx.session_id,
                skipped = ?outcome.skipped,
                "grok: some CC-Panes skills were not linked into .grok/skills (user content / tracked / unsafe name)"
            );
        }
    }

    fn build_command_with_channel(
        &self,
        ctx: &CliAdapterContext,
        skill_channel: GrokSkillChannel,
    ) -> Result<CliCommandResult> {
        // Wallpaper transparency is handled by the terminal renderer; keep
        // Grok's native full TUI behavior.

        // MCP：项目级 `.grok/config.toml`（见模块头）。隔离请求只能声明：per-launch disable
        // 做不到，写进项目文件的 enabled=false 会影响同项目的其他会话（由写入器统一 warn）。
        Self::migrate_legacy_user_mcp(ctx);
        let mcp = crate::project_mcp::sync_for_launch(
            ctx,
            &crate::project_mcp_dialects::GROK,
            &crate::project_mcp::ccpanes_http(ctx),
        );

        let mut input = LaunchArgsInput::local(ctx);
        // 技能挂载（docs/110 批 1）：按版本分流（见模块头）。旧版顶层 `--plugin-dir <PATH>`
        // 可重复、挂载根直接传；1.0.x 顶层没有这个参数（传了 clap 直接拒绝启动），改链接进项目。
        match skill_channel {
            GrokSkillChannel::PluginDirFlag => {
                input.skill_mounts = ctx
                    .skill_mount_paths
                    .iter()
                    .filter(|dir| Path::new(dir).is_dir())
                    .cloned()
                    .collect();
            }
            GrokSkillChannel::ProjectSkillLinks => Self::link_project_skills(ctx),
        }

        let launch = build_launch_args(self, &ctx.session_id, &input)?;
        let (command, args) = ctx.resolve_launch(&self.info.executable, launch.args)?;
        let mut env_inject = mcp.env;
        env_inject.extend(launch.env);

        info!(
            session_id = %ctx.session_id,
            command = %command,
            resume_id = ?ctx.resume_id,
            issued_session_id = ?ctx.issued_session_id,
            screen_mode_env = ?env_inject.get(GROK_SCREEN_MODE_ENV),
            args = ?crate::redact_args_for_log(&args),
            "grok: build_command result"
        );

        Ok(CliCommandResult {
            command,
            args,
            env_remove: vec![],
            env_inject,
        })
    }
}

/// 把被删表头上方的注释挂到文档顺序里的下一张表上（没有就放到文件末尾）。
fn reattach_comment(document: &mut DocumentMut, position: Option<usize>, comment: &str) {
    fn collect(
        table: &toml_edit::Table,
        path: &mut Vec<String>,
        out: &mut Vec<(usize, Vec<String>)>,
    ) {
        for (key, item) in table.iter() {
            if let Item::Table(child) = item {
                path.push(key.to_string());
                if let (Some(pos), false) = (child.position(), child.is_implicit()) {
                    out.push((pos, path.clone()));
                }
                collect(child, path, out);
                path.pop();
            }
        }
    }
    let after = position.unwrap_or(0);
    let mut candidates = Vec::new();
    collect(document.as_table(), &mut Vec::new(), &mut candidates);
    let next = candidates
        .into_iter()
        .filter(|(pos, _)| *pos > after)
        .min_by_key(|(pos, _)| *pos)
        .map(|(_, path)| path);
    let target = next.and_then(|path| {
        let mut table = document.as_table_mut();
        for key in &path {
            table = table.get_mut(key)?.as_table_mut()?;
        }
        Some(table)
    });
    match target {
        Some(table) => {
            let existing = table
                .decor()
                .prefix()
                .and_then(|raw| raw.as_str())
                .unwrap_or("")
                .to_string();
            table.decor_mut().set_prefix(format!("{comment}{existing}"));
        }
        None => {
            let trailing = document.trailing().as_str().unwrap_or("").to_string();
            document.set_trailing(format!("{trailing}{comment}"));
        }
    }
}

impl Default for GrokAdapter {
    fn default() -> Self {
        Self::new()
    }
}

fn parse_grok_user_mcp(content: &str) -> Result<Vec<crate::discovery::UserMcpServer>, String> {
    use crate::discovery::{parse_user_mcp, UserMcpDialect, UserMcpFormat};
    parse_user_mcp(
        content,
        &UserMcpDialect {
            format: UserMcpFormat::Toml,
            servers_keys: &["mcp_servers"],
            url_keys: &[("url", "http")],
            header_keys: &["headers"],
        },
    )
}

impl CliToolAdapter for GrokAdapter {
    fn descriptor(&self) -> &'static CliDescriptor {
        &DESCRIPTOR
    }

    fn info(&self) -> &CliToolInfo {
        &self.info
    }

    fn capabilities(&self) -> &CliToolCapabilities {
        &self.caps
    }

    /// `$GROK_HOME/skills`（默认 `~/.grok/skills`；1.0.92 `grok inspect` 实测列为 user）。
    fn user_skills_dir(&self) -> Option<PathBuf> {
        Self::real_grok_home().map(|home| home.join("skills"))
    }

    fn project_skill_roots(&self) -> &'static [&'static str] {
        &[".grok/skills"]
    }

    /// `$GROK_HOME/config.toml` 的 `[mcp_servers.<name>]`（docs.x.ai/build/features/mcp-servers，
    /// 1.0.92 `grok inspect` 实测），请求头键是 `headers`。
    fn user_mcp_config(&self, _data_dir: &Path) -> Option<crate::discovery::UserMcpConfig> {
        crate::discovery::UserMcpConfig::at(Self::user_config_path(), parse_grok_user_mcp)
    }

    fn uninstall_residues(&self) -> Vec<crate::UninstallResidue> {
        vec![crate::UninstallResidue::host_recorded_backup(
            ".grok/config.toml.bak",
        )]
    }

    /// docs/110 当前注入面，守卫见 tests/injection_profile_honesty.rs。
    /// - MCP（批 2）：项目级 `.grok/config.toml`（同项目会话共享），ccpanes 与远程请求头都用
    ///   `${VAR}` 占位符，各会话展开成自己的端口 / token / launchId；没有 SSE；隔离只能声明。
    /// - 技能（批 1）：1.0.x 链接进已登记启动目录的 `.grok/skills/<name>`（项目文件，收据 + 租约）；
    ///   顶层还认 `--plugin-dir` 的旧版照旧经参数传挂载根（按 `--help` 探测分流，见模块头）。
    ///   `--rules` 是提示词通道。WSL 不经 adapter、不传挂载，技能只靠提示词回退（Partial），
    ///   MCP 只有 ccpanes（Partial）。
    fn injection_profile(&self) -> crate::InjectionProfile {
        use crate::injection_profile::*;
        InjectionProfile {
            mcp: project_file_mcp(false, true, vec![]),
            skills: SkillsInjection {
                mount: SkillMount::ProjectFile,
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

    fn cleanup_user_injections(&self) -> Result<Vec<PathBuf>> {
        let Some(path) = Self::user_config_path() else {
            return Ok(Vec::new());
        };
        if Self::remove_ccpanes_entry_at(&path)? {
            Ok(vec![path])
        } else {
            Ok(Vec::new())
        }
    }

    fn launch_args(&self, input: &LaunchArgsInput<'_>) -> Result<LaunchArgs> {
        let options = input.adapter_options;
        let mut args = Vec::new();
        push_model(&mut args, input);

        // Resume 优先；新会话由 CC-Panes 预发确定性 id（同 Claude 模式）
        if let Some(resume_id) = input.resume_id {
            push_flag(&mut args, "--resume", resume_id);
        } else if let Some(issued) = input.issued_session_id {
            push_flag(&mut args, "--session-id", issued);
        }
        if input.yolo_mode {
            args.push("--always-approve".to_string());
        }
        // `--rules`：追加到 system prompt（Grok 的 --append-system-prompt 等价物）
        if let Some(prompt) = input.append_system_prompt.and_then(nonblank) {
            push_flag(&mut args, "--rules", prompt);
        }
        for plugin_dir in &input.skill_mounts {
            push_flag(&mut args, "--plugin-dir", plugin_dir);
        }
        // effort → `--reasoning-effort <v>`（实机 --help 确认该 flag 存在，别名 --effort）。
        // 与 codex 不同：Grok 未在 --help 里声明取值枚举，实测传非法值也不被 clap 拒绝
        // （先撞的是未登录错误），故按自由字符串透传 CC-Panes 的档位名，不做映射收窄。
        if let Some(effort) = crate::effort_from_options(options) {
            push_flag(&mut args, "--reasoning-effort", effort);
        }
        // maxTurns → `--max-turns <N>`（实机 --help 确认）
        if let Some(max_turns) = crate::max_turns_from_options(options) {
            push_flag(&mut args, "--max-turns", max_turns.to_string());
        }
        // extraArgs 追加在位置参数 prompt 之前（逃生阀：用户可自行补任何 flag）
        args.extend(crate::extra_args_from_options(options));
        // [PROMPT] 位置参数（必须在所有 --option 之后）
        args.extend(input.initial_prompt.map(str::to_string));

        // verbose 无对应 flag（Grok 只有 --debug / --debug-file，语义是写调试日志而非
        // 终端详细输出）；能力位 supports_verbose_flag=false 让前端置灰。
        let mut unsupported = vec![LaunchOption::Verbose];
        // Grok 的托管会话默认使用 fullscreen；滚轮是否可用由终端的
        // alternate-buffer / mouse-report / viewport 链路独立决定。
        let mut env = BTreeMap::new();
        if input.runtime == LaunchRuntime::Local {
            let screen_mode = screen_mode_from_options(options);
            if screen_mode != "inherit" {
                env.insert(GROK_SCREEN_MODE_ENV.to_string(), screen_mode);
            }
        } else {
            // WSL / SSH 一直没有下发屏幕模式，沿用对端 Grok 自己的设置
            unsupported.push(LaunchOption::ScreenMode);
        }
        Ok(LaunchArgs {
            args,
            env,
            dropped: input.dropped(&unsupported),
        })
    }

    fn build_command(&self, ctx: &CliAdapterContext) -> Result<CliCommandResult> {
        self.build_command_with_channel(ctx, Self::skill_channel_for(ctx))
    }

    // ============ cc-pane 抽象事件映射 ============
    //
    // Grok Build 的 hook 事件名与 Claude 高度同构（SessionStart / PostToolUse /
    // UserPromptSubmit / Stop / Notification 等）。此层是纯映射，不依赖 hooks
    // 配置文件位置；`supports_project_hooks` 待实机确认配置面后再开启。

    fn decode_hook(&self, payload: &serde_json::Value) -> crate::HookInfo {
        use crate::hook_turn::text_field;
        crate::HookInfo {
            prompt: text_field(payload, &["prompt"]),
            prompt_id: None,
            transcript_path: text_field(payload, &["transcriptPath", "transcript_path"]),
            last_reply: text_field(payload, &["lastAssistantMessage", "last_assistant_message"]),
            ..crate::HookInfo::default()
        }
        .with_claude_style_tool(payload)
    }

    fn map_cc_pane_event(&self, event: &CcPaneEvent) -> Option<NativeHookBinding> {
        match event {
            CcPaneEvent::SessionInit => {
                Some(NativeHookBinding::new("SessionStart", Some("startup"), 10))
            }
            CcPaneEvent::SessionResume => {
                Some(NativeHookBinding::new("SessionStart", Some("resume"), 10))
            }
            CcPaneEvent::SessionEnd => Some(NativeHookBinding::new("SessionEnd", None, 5)),
            CcPaneEvent::PromptBefore => Some(NativeHookBinding::new("UserPromptSubmit", None, 10)),
            CcPaneEvent::ToolBefore(matcher) => Some(NativeHookBinding::new(
                "PreToolUse",
                self.render_cc_pane_tool_matcher(matcher).as_deref(),
                60,
            )),
            CcPaneEvent::ToolAfter(matcher) => Some(NativeHookBinding::new(
                "PostToolUse",
                self.render_cc_pane_tool_matcher(matcher).as_deref(),
                5,
            )),
            CcPaneEvent::TurnEnd => Some(NativeHookBinding::new("Stop", None, 10)),
            // 与 Claude 同口径收窄到两类：grok 每个工具前都会发例行
            // permission_prompt 通知（bypass 模式也发），无 matcher 会把
            // 「正在跑工具」全判成 waiting——cli-hook 侧另有例行文案丢弃兜底。
            CcPaneEvent::WaitingInput => Some(NativeHookBinding::new(
                "Notification",
                Some("permission_prompt|elicitation_dialog"),
                5,
            )),
            // Grok 有 PreCompact / StopFailure 事件的文档线索但未实机确认，先不映射
            CcPaneEvent::BeforeCompact | CcPaneEvent::Error => None,
        }
    }

    fn unsupported_cc_pane_event_reason(&self, event: &CcPaneEvent) -> Option<&'static str> {
        match event {
            CcPaneEvent::BeforeCompact | CcPaneEvent::Error => Some(CC_PANE_EVENT_UNSUPPORTED),
            _ => None,
        }
    }

    fn render_cc_pane_tool_matcher(&self, matcher: &ToolMatcher) -> Option<String> {
        // Grok matcher 与 Claude 同形（精确名 / `|` 分隔）；path_glob / bash_cmd_prefix
        // 细粒度判断留给 hook 子命令在 stdin 解析阶段完成。
        let tool_str = match matcher.tool {
            ToolKind::Any => return None,
            ToolKind::Bash => "Bash",
            ToolKind::Write => "Write",
            ToolKind::Edit => "Edit",
            ToolKind::Read => "Read",
            ToolKind::Custom => return None,
        };
        Some(tool_str.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn test_context(executable_override: Option<&str>) -> CliAdapterContext {
        CliAdapterContext {
            session_id: "test-session".to_string(),
            project_path: "/tmp/project".to_string(),
            workspace_path: None,
            provider: None,
            executable_override: executable_override.map(str::to_string),
            adapter_options: Default::default(),
            resume_id: None,
            issued_session_id: None,
            skip_mcp: true,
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
    fn build_command_injects_fullscreen_screen_mode_by_default() {
        let adapter = GrokAdapter::new();
        let ctx = test_context(Some("/opt/grok/bin/grok"));

        let result = adapter.build_command(&ctx).unwrap();

        assert_eq!(
            result
                .env_inject
                .get(GROK_SCREEN_MODE_ENV)
                .map(String::as_str),
            Some("fullscreen"),
        );
    }

    #[test]
    fn build_command_screen_mode_option_overrides_default() {
        let adapter = GrokAdapter::new();
        let mut ctx = test_context(Some("/opt/grok/bin/grok"));
        ctx.adapter_options
            .insert("screenMode".into(), "minimal".into());

        let result = adapter.build_command(&ctx).unwrap();

        assert_eq!(
            result
                .env_inject
                .get(GROK_SCREEN_MODE_ENV)
                .map(String::as_str),
            Some("minimal"),
        );
    }

    #[test]
    fn build_command_screen_mode_inherit_skips_injection() {
        let adapter = GrokAdapter::new();
        let mut ctx = test_context(Some("/opt/grok/bin/grok"));
        ctx.adapter_options
            .insert("screenMode".into(), "inherit".into());

        let result = adapter.build_command(&ctx).unwrap();

        assert!(!result.env_inject.contains_key(GROK_SCREEN_MODE_ENV));
    }

    #[test]
    fn build_command_invalid_screen_mode_falls_back_to_fullscreen() {
        let adapter = GrokAdapter::new();
        let mut ctx = test_context(Some("/opt/grok/bin/grok"));
        ctx.adapter_options
            .insert("screenMode".into(), "bogus".into());

        let result = adapter.build_command(&ctx).unwrap();

        assert_eq!(
            result
                .env_inject
                .get(GROK_SCREEN_MODE_ENV)
                .map(String::as_str),
            Some("fullscreen"),
        );
    }

    #[test]
    fn build_command_resume_takes_priority_over_issued_id() {
        let adapter = GrokAdapter::new();
        let mut ctx = test_context(Some("/opt/grok/bin/grok"));
        ctx.resume_id = Some("session-abc".to_string());
        ctx.issued_session_id = Some("issued-should-be-ignored".to_string());
        ctx.initial_prompt = Some("hello".to_string());

        let result = adapter.build_command(&ctx).unwrap();

        assert_eq!(result.command, "/opt/grok/bin/grok");
        assert!(result
            .args
            .windows(2)
            .any(|pair| pair[0] == "--resume" && pair[1] == "session-abc"));
        assert!(!result.args.iter().any(|arg| arg == "--session-id"));
        assert_eq!(result.args.last().map(String::as_str), Some("hello"));
    }

    #[test]
    fn build_command_maps_per_launch_effort_and_max_turns() {
        let adapter = GrokAdapter::new();
        let mut ctx = test_context(Some("/opt/grok/bin/grok"));
        ctx.adapter_options.insert("effort".into(), "high".into());
        ctx.adapter_options
            .insert("maxTurns".into(), serde_json::json!(12));
        ctx.adapter_options
            .insert("extraArgs".into(), serde_json::json!(["--no-memory"]));
        ctx.initial_prompt = Some("do the thing".to_string());

        let result = adapter.build_command(&ctx).unwrap();

        assert!(result
            .args
            .windows(2)
            .any(|pair| pair[0] == "--reasoning-effort" && pair[1] == "high"));
        assert!(result
            .args
            .windows(2)
            .any(|pair| pair[0] == "--max-turns" && pair[1] == "12"));
        assert!(result.args.iter().any(|arg| arg == "--no-memory"));
        // 位置参数 prompt 必须排在所有 option 之后，否则 Grok 会把后续 flag 当 prompt 的一部分。
        assert_eq!(result.args.last().map(String::as_str), Some("do the thing"));
    }

    #[test]
    fn build_command_skips_unset_and_invalid_per_launch_options() {
        let adapter = GrokAdapter::new();
        let mut ctx = test_context(Some("/opt/grok/bin/grok"));
        // "default"/未知档不是合法 effort，不得注入空 flag。
        ctx.adapter_options
            .insert("effort".into(), "default".into());
        // verbose 在 Grok 上无对应 flag，即使传了也不能凭空造一个。
        ctx.adapter_options
            .insert("verbose".into(), serde_json::json!(true));

        let result = adapter.build_command(&ctx).unwrap();

        assert!(!result.args.iter().any(|arg| arg == "--reasoning-effort"));
        assert!(!result.args.iter().any(|arg| arg == "--max-turns"));
        assert!(!result.args.iter().any(|arg| arg == "--verbose"));
        assert!(!result.args.iter().any(|arg| arg == "--debug"));
    }

    #[test]
    fn build_command_new_session_uses_issued_session_id() {
        let adapter = GrokAdapter::new();
        let mut ctx = test_context(Some("/opt/grok/bin/grok"));
        ctx.issued_session_id = Some("11111111-2222-3333-4444-555555555555".to_string());

        let result = adapter.build_command(&ctx).unwrap();

        assert!(result
            .args
            .windows(2)
            .any(|pair| pair[0] == "--session-id"
                && pair[1] == "11111111-2222-3333-4444-555555555555"));
        assert!(!result.args.iter().any(|arg| arg == "--resume"));
    }

    #[test]
    fn build_command_keeps_full_tui() {
        let adapter = GrokAdapter::new();
        let ctx = test_context(Some("/opt/grok/bin/grok"));

        let result = adapter.build_command(&ctx).unwrap();

        assert!(!result.args.iter().any(|arg| arg == "--mini"));
        assert!(!result.args.iter().any(|arg| arg == "--minimal"));
    }

    #[test]
    fn yolo_mode_appends_always_approve() {
        let adapter = GrokAdapter::new();
        let mut ctx = test_context(Some("/opt/grok/bin/grok"));
        ctx.yolo_mode = true;

        let result = adapter.build_command(&ctx).unwrap();

        assert!(result.args.iter().any(|arg| arg == "--always-approve"));
    }

    #[test]
    fn append_system_prompt_uses_rules_flag() {
        let adapter = GrokAdapter::new();
        let mut ctx = test_context(Some("/opt/grok/bin/grok"));
        ctx.append_system_prompt = Some("CC-Panes launch profile skill".to_string());

        let result = adapter.build_command(&ctx).unwrap();

        assert!(result
            .args
            .windows(2)
            .any(|pair| pair[0] == "--rules" && pair[1] == "CC-Panes launch profile skill"));
    }

    #[test]
    fn blank_system_prompt_is_skipped() {
        let adapter = GrokAdapter::new();
        let mut ctx = test_context(Some("/opt/grok/bin/grok"));
        ctx.append_system_prompt = Some("   ".to_string());

        let result = adapter.build_command(&ctx).unwrap();

        assert!(!result.args.iter().any(|arg| arg == "--rules"));
    }

    #[test]
    fn legacy_user_entries_are_removed_but_user_servers_survive() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("config.toml");
        fs::write(
            &path,
            r#"# my grok config
[mcp_servers.ccpanes]
url = "http://127.0.0.1:37123/mcp?token=secret"
enabled = true

[mcp_servers.shared-a]
url = "http://127.0.0.1:41000/mcp"
enabled = true

[mcp_servers.shared-b]
url = "http://127.0.0.1:41001/mcp"
enabled = true
startup_timeout_sec = 60

[mcp_servers.fetch]
url = "http://127.0.0.1:3000/mcp"
"#,
        )
        .unwrap();
        let shared = HashMap::from([
            (
                "shared-a".to_string(),
                "http://127.0.0.1:41000/mcp".to_string(),
            ),
            (
                "shared-b".to_string(),
                "http://127.0.0.1:41001/mcp".to_string(),
            ),
        ]);
        // 用户已有的备份不被迁移覆盖，也不登记成我们的；没有时才写并登记。
        let data = tempdir().unwrap();
        let backup = dir.path().join("config.toml.bak");
        let original = fs::read_to_string(&path).unwrap();
        fs::write(&backup, "# mine\n").unwrap();
        assert!(GrokAdapter::remove_legacy_entries_at(&path, &shared, Some(data.path())).unwrap());
        assert_eq!(fs::read_to_string(&backup).unwrap(), "# mine\n");
        assert!(!crate::config_backup::remove_own_backup(data.path(), &backup).unwrap());
        fs::remove_file(&backup).unwrap();
        fs::write(&path, &original).unwrap();
        assert!(GrokAdapter::remove_legacy_entries_at(&path, &shared, Some(data.path())).unwrap());
        assert_eq!(fs::read_to_string(&backup).unwrap(), original);
        assert!(crate::config_backup::remove_own_backup(data.path(), &backup).unwrap());
        let content = fs::read_to_string(&path).unwrap();
        assert!(content.contains("# my grok config"));
        assert!(!content.contains("[mcp_servers.ccpanes]"));
        assert!(!content.contains("[mcp_servers.shared-a]"));
        // 用户改过（多了键）的同名条目不是我们写的原样，保留
        assert!(content.contains("[mcp_servers.shared-b]"));
        assert!(content.contains("[mcp_servers.fetch]"));
        assert!(!GrokAdapter::remove_legacy_entries_at(&path, &shared, None).unwrap());
    }

    #[test]
    fn remove_ccpanes_entry_only_removes_managed_entry() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("config.toml");
        fs::write(
            &path,
            r#"[mcp_servers.fetch]
url = "http://127.0.0.1:3000/mcp"

[mcp_servers.ccpanes]
url = "http://127.0.0.1:37123/mcp?token=secret"
enabled = true
"#,
        )
        .unwrap();

        assert!(GrokAdapter::remove_ccpanes_entry_at(&path).unwrap());
        let content = fs::read_to_string(&path).unwrap();
        assert!(!content.contains("ccpanes"));
        assert!(content.contains("[mcp_servers.fetch]"));

        // 用户自定义（签名不符）的 ccpanes 不被移除
        fs::write(
            &path,
            r#"[mcp_servers.ccpanes]
url = "https://example.com/mcp"
"#,
        )
        .unwrap();
        assert!(!GrokAdapter::remove_ccpanes_entry_at(&path).unwrap());
        assert!(fs::read_to_string(&path).unwrap().contains("example.com"));
    }

    #[test]
    fn ccpanes_url_signature_detection() {
        assert!(GrokAdapter::is_ccpanes_mcp_url(
            "http://127.0.0.1:37123/mcp?token=abc"
        ));
        assert!(GrokAdapter::is_ccpanes_mcp_url(
            "http://localhost:9000/mcp?token=abc&launchId=x"
        ));
        assert!(!GrokAdapter::is_ccpanes_mcp_url("https://example.com/mcp"));
        assert!(!GrokAdapter::is_ccpanes_mcp_url(
            "http://127.0.0.1:9000/other?token=abc"
        ));
        assert!(!GrokAdapter::is_ccpanes_mcp_url(
            "http://127.0.0.1:9000/mcp"
        ));
    }

    // ============ 技能通道按版本分流（grok 1.0.92 顶层不认 --plugin-dir） ============

    /// grok 1.0.92 顶层 `--help` 的节选（2026-12 实机）：没有 `--plugin-dir`，它只在 `grok agent` 下。
    const HELP_1_0_92: &str = "Grok Build TUI\n\nUsage: grok [OPTIONS] [PROMPT]... [COMMAND]\n\n\
Options:\n      --add-dir <DIR>\n      --always-approve\n          Auto-approve all tool executions\n\
  -m, --model <MODEL>\n      --max-turns <N>\n  -r, --resume [<SESSION_ID_OR_TITLE>]\n\
      --reasoning-effort <EFFORT>\n      --rules <RULES>\n  -s, --session-id <SESSION_ID>\n\n\
Commands:\n  agent        Run Grok without the interactive UI\n  mcp          Manage MCP server configurations\n\
  plugin       Manage plugins and marketplace sources\n";

    /// 认顶层 `--plugin-dir` 的旧版帮助。
    const HELP_LEGACY: &str =
        "Usage: grok [OPTIONS] [PROMPT]...\n\nOptions:\n      --always-approve\n\
      --plugin-dir <PATH>\n          Load a plugin from a directory\n  -m, --model <MODEL>\n";

    struct SkillFixture {
        _root: tempfile::TempDir,
        project: PathBuf,
        data: PathBuf,
        mount: PathBuf,
    }

    fn skill_fixture() -> SkillFixture {
        let root = tempdir().unwrap();
        let project = root.path().join("project");
        let data = root.path().join("data");
        let mount = root.path().join("mount");
        let skill = mount.join("skills").join("ccpanes-demo");
        for dir in [&project, &data, &skill] {
            fs::create_dir_all(dir).unwrap();
        }
        fs::write(
            skill.join("SKILL.md"),
            "---\nname: ccpanes-demo\ndescription: demo\n---\nbody\n",
        )
        .unwrap();
        SkillFixture {
            _root: root,
            project,
            data,
            mount,
        }
    }

    fn skill_context(fx: &SkillFixture, session: &str) -> CliAdapterContext {
        let mut ctx = test_context(Some("/opt/grok/bin/grok"));
        ctx.session_id = session.to_string();
        ctx.project_path = fx.project.to_string_lossy().into_owned();
        ctx.data_dir = fx.data.clone();
        ctx.skill_mount_paths = vec![fx.mount.to_string_lossy().into_owned()];
        ctx
    }

    fn plugin_dir_values(args: &[String]) -> Vec<&str> {
        args.windows(2)
            .filter(|pair| pair[0] == "--plugin-dir")
            .map(|pair| pair[1].as_str())
            .collect()
    }

    #[test]
    fn help_probe_detects_top_level_plugin_dir_only_on_legacy_builds() {
        assert!(!help_lists_top_level_plugin_dir(HELP_1_0_92));
        assert!(help_lists_top_level_plugin_dir(HELP_LEGACY));
        assert_eq!(
            skill_channel_from_probe(Some(false)),
            GrokSkillChannel::ProjectSkillLinks
        );
        assert_eq!(
            skill_channel_from_probe(Some(true)),
            GrokSkillChannel::PluginDirFlag
        );
        // 探测失败按新版处理：不冒险传一个会被 clap 拒掉整个启动的参数。
        assert_eq!(
            skill_channel_from_probe(None),
            GrokSkillChannel::ProjectSkillLinks
        );
    }

    #[test]
    fn legacy_channel_passes_plugin_dir() {
        let fx = skill_fixture();
        let ctx = skill_context(&fx, "grok-legacy");
        let result = GrokAdapter::new()
            .build_command_with_channel(&ctx, GrokSkillChannel::PluginDirFlag)
            .unwrap();
        assert_eq!(
            plugin_dir_values(&result.args),
            vec![fx.mount.to_str().unwrap()]
        );
        assert!(!crate::project_skills::project_skills_dir_for(&fx.project, "grok").exists());
    }

    #[test]
    fn grok_1_0_92_links_skills_into_project_instead_of_plugin_dir() {
        let fx = skill_fixture();
        let mut ctx = skill_context(&fx, "grok-new");
        ctx.yolo_mode = true;
        ctx.issued_session_id = Some("11111111-2222-3333-4444-555555555555".into());
        ctx.adapter_options
            .insert("__ccpanesModelId".into(), "grok-4.5".into());
        let result = GrokAdapter::new()
            .build_command_with_channel(&ctx, GrokSkillChannel::ProjectSkillLinks)
            .unwrap();

        assert!(!result.args.iter().any(|arg| arg == "--plugin-dir"));
        // 其余参数都是 1.0.92 顶层 `--help` 里还在的 flag。
        for flag in ["--always-approve", "--session-id", "--model"] {
            assert!(result.args.iter().any(|arg| arg == flag), "{flag}");
            assert!(
                HELP_1_0_92.contains(flag),
                "{flag} missing from 1.0.92 help"
            );
        }
        let link =
            crate::project_skills::project_skills_dir_for(&fx.project, "grok").join("ccpanes-demo");
        assert!(fs::symlink_metadata(&link).is_ok());
        assert!(fs::read_to_string(link.join("SKILL.md"))
            .unwrap()
            .contains("body"));
        assert!(crate::launch_notices::take("grok-new").is_empty());

        // 会话结束按租约收掉链接与我们建的目录。
        crate::project_skills::release_session(&fx.data, "grok-new");
        assert!(fs::symlink_metadata(&link).is_err());
        assert!(!fx.project.join(".grok").exists());
    }

    #[test]
    fn grok_1_0_92_warns_when_launch_dir_is_not_registered() {
        let fx = skill_fixture();
        let mut ctx = skill_context(&fx, "grok-unregistered");
        ctx.adapter_options.insert(
            crate::REGISTERED_ROOTS_OPTION.into(),
            serde_json::json!([fx.data.to_string_lossy()]),
        );
        let result = GrokAdapter::new()
            .build_command_with_channel(&ctx, GrokSkillChannel::ProjectSkillLinks)
            .unwrap();

        assert!(!result.args.iter().any(|arg| arg == "--plugin-dir"));
        assert!(!fx.project.join(".grok").exists());
        let notices = crate::launch_notices::take("grok-unregistered");
        assert_eq!(notices.len(), 1);
        assert_eq!(notices[0].kind, crate::launch_notices::SKILLS_NOT_MOUNTED);
        assert_eq!(notices[0].reason, "launchDirNotRegistered");
        assert!(notices[0].message.contains("Grok 这个版本无法按会话挂技能"));
    }

    #[test]
    fn no_skills_means_no_probe_no_links_no_warning() {
        let fx = skill_fixture();
        let mut ctx = skill_context(&fx, "grok-noskills");
        ctx.skill_mount_paths.clear();
        assert_eq!(
            GrokAdapter::skill_channel_for(&ctx),
            GrokSkillChannel::ProjectSkillLinks
        );
        let result = GrokAdapter::new().build_command(&ctx).unwrap();
        assert!(!result.args.iter().any(|arg| arg == "--plugin-dir"));
        assert!(!fx.project.join(".grok").join("skills").exists());
        assert!(crate::launch_notices::take("grok-noskills").is_empty());
    }

    /// 端到端：假 `grok` 可执行文件按版本打印不同的顶层帮助，build_command 据此分流。
    #[cfg(unix)]
    #[test]
    fn build_command_probes_the_installed_grok_help() {
        use std::os::unix::fs::PermissionsExt;
        for (help, expect_plugin_dir) in [(HELP_1_0_92, false), (HELP_LEGACY, true)] {
            let fx = skill_fixture();
            let bin = fx.data.join("grok");
            let help_file = fx.data.join("help.txt");
            fs::write(&help_file, help).unwrap();
            fs::write(
                &bin,
                format!(
                    "#!/bin/sh\n[ \"$1\" = \"--help\" ] && cat '{}' && exit 0\nexit 2\n",
                    help_file.display()
                ),
            )
            .unwrap();
            fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).unwrap();
            let mut ctx = skill_context(&fx, &format!("grok-probe-{expect_plugin_dir}"));
            ctx.executable_override = Some(bin.to_string_lossy().into_owned());

            let result = GrokAdapter::new().build_command(&ctx).unwrap();

            assert_eq!(
                result.args.iter().any(|arg| arg == "--plugin-dir"),
                expect_plugin_dir
            );
            let linked = crate::project_skills::project_skills_dir_for(&fx.project, "grok")
                .join("ccpanes-demo")
                .exists();
            assert_eq!(linked, !expect_plugin_dir);
            crate::project_skills::release_session(&fx.data, &ctx.session_id);
        }
    }

    // ============ cc-pane 抽象事件映射测试 ============

    #[test]
    fn map_cc_pane_event_coverage() {
        let a = GrokAdapter::new();

        let init = a.map_cc_pane_event(&CcPaneEvent::SessionInit).unwrap();
        assert_eq!(init.event, "SessionStart");
        assert_eq!(init.matcher.as_deref(), Some("startup"));

        let resume = a.map_cc_pane_event(&CcPaneEvent::SessionResume).unwrap();
        assert_eq!(resume.matcher.as_deref(), Some("resume"));

        assert_eq!(
            a.map_cc_pane_event(&CcPaneEvent::SessionEnd).unwrap().event,
            "SessionEnd"
        );
        assert_eq!(
            a.map_cc_pane_event(&CcPaneEvent::PromptBefore)
                .unwrap()
                .event,
            "UserPromptSubmit"
        );
        assert_eq!(
            a.map_cc_pane_event(&CcPaneEvent::TurnEnd).unwrap().event,
            "Stop"
        );
        assert_eq!(
            a.map_cc_pane_event(&CcPaneEvent::WaitingInput)
                .unwrap()
                .event,
            "Notification"
        );

        let tool_after = a
            .map_cc_pane_event(&CcPaneEvent::ToolAfter(ToolMatcher {
                tool: ToolKind::Bash,
                path_glob: None,
                bash_cmd_prefix: None,
            }))
            .unwrap();
        assert_eq!(tool_after.event, "PostToolUse");
        assert_eq!(tool_after.matcher.as_deref(), Some("Bash"));

        // 未确认事件不映射，且有原因
        assert!(a.map_cc_pane_event(&CcPaneEvent::BeforeCompact).is_none());
        assert!(a.map_cc_pane_event(&CcPaneEvent::Error).is_none());
        assert!(a
            .unsupported_cc_pane_event_reason(&CcPaneEvent::BeforeCompact)
            .is_some());
        assert!(a
            .unsupported_cc_pane_event_reason(&CcPaneEvent::TurnEnd)
            .is_none());
    }
}
