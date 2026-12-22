//! 终端设置。

use super::default_true;
use serde::{Deserialize, Serialize};

pub(super) const DEFAULT_TERMINAL_FONT_SIZE: u16 = 15;
const MIN_TERMINAL_FONT_SIZE: u16 = 10;
const MAX_TERMINAL_FONT_SIZE: u16 = 32;

/// 终端设置
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalSettings {
    pub font_size: u16,
    pub font_family: String,
    pub cursor_style: String, // "block" | "underline" | "bar"
    pub cursor_blink: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor_color: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor_accent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selection_background: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selection_foreground: Option<String>,
    /// UI-only gate; each completed task must also explicitly opt in. Never kills a PTY.
    #[serde(default)]
    pub auto_close_completed_tasks: bool,
    pub scrollback: u32,
    /// 终端主题: "followApp" | "dark" | "light"
    #[serde(default = "default_terminal_theme_mode")]
    pub theme_mode: String,
    /// 终端渲染器: "auto" | "webgl" | "dom"
    #[serde(default = "default_terminal_renderer_mode")]
    pub renderer_mode: String,
    /// 新建终端使用的引擎: "xterm"（默认）| "ghostty"（实验，libghostty-vt WASM + Canvas）。
    /// 只影响之后新建的终端；未知值回退 "xterm"。
    #[serde(default = "default_terminal_engine")]
    pub terminal_engine: String,
    /// 按 CLI 覆盖终端缓冲模式: cliToolId -> "strip"(剥 alt-screen 保滚动历史) | "native"(原样透传)。
    /// None/缺省时前端按内置默认(claude=strip, 其余=native), 见 docs/73 §2.x。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cli_buffer_modes: Option<std::collections::HashMap<String, String>>,
    /// Display context usage indicators in terminal status bars.
    #[serde(default = "default_true")]
    pub show_context_usage: bool,
    /// 启动 Claude 前自动信任已登记的项目与工作空间，不再弹目录信任确认。默认关闭。
    #[serde(default)]
    pub auto_trust_registered_projects: bool,
    /// Display the bottom status bar of each terminal tab. When off, the whole
    /// status bar (cli label / model / effort / context usage / project path)
    /// collapses and the tab gains the vertical space.
    #[serde(default = "default_true")]
    pub show_status_bar: bool,
    /// Show the per-session task queue and allow backend automatic dispatch.
    #[serde(
        default = "default_true",
        deserialize_with = "deserialize_bool_default_true"
    )]
    pub task_queue_enabled: bool,
    /// Show local file and directory paths in terminal output as clickable links.
    #[serde(default = "default_true")]
    pub path_links_enabled: bool,
    /// 用户选择的 Shell ID（如 "pwsh", "cmd", "git-bash"），None 表示自动探测
    #[serde(default)]
    pub shell: Option<String>,
    /// 禁用 ConPTY 输出 sanitize（默认 true，即禁用 sanitize，因为 dwFlags=0 已解决根本问题）
    #[serde(default)]
    pub disable_conpty_sanitize: Option<bool>,
    /// 启用旧版 resume id backfill（扫目录按 mtime 猜测，已被确定性绑定取代）。
    /// 默认 false；仅排障时打开。过渡一两个版本后整套 backfill 将移除。
    #[serde(default)]
    pub resume_id_backfill_enabled: Option<bool>,
    /// 终端会话共享：PTY 托管到 cc-panes-daemon 独立进程，桌面与 Web/移动端
    /// 附着同一批活会话（"无缝接力"）。重启应用生效。默认开启，让远程镜像开箱即用；
    /// 环境变量 CCPANES_TERMINAL_DAEMON 仍可覆盖强制开启（排障用）。
    #[serde(default = "default_daemon_enabled")]
    pub daemon_enabled: bool,
    /// daemon 孤儿会话过期时间（分钟）：会话无人查看（无 WS 订阅且无 HTTP 访问）
    /// 超过该时长后由 daemon 按先进先出回收。改动无需重启 daemon，
    /// 下一轮 sweep（约 60s）生效。要禁用回收请用 `daemon_orphan_reaper_disabled`，
    /// 历史值 0（旧默认"永不过期"）会在 merge_missing_defaults 中升为默认 TTL。
    #[serde(default = "default_daemon_orphan_ttl_minutes")]
    pub daemon_orphan_ttl_minutes: u32,
    /// 禁用 daemon 孤儿会话回收（true = 永不回收）。取代旧的"TTL=0 表示永不过期"语义。
    #[serde(default)]
    pub daemon_orphan_reaper_disabled: bool,
    /// 跨端快照覆盖的差集真杀开闸（默认 false = 只打 would-kill 观察日志）。
    /// 开闸前提：观察期零误报（与孤儿对账 GC 逐条互证），见 docs/78。
    #[serde(default)]
    pub snapshot_apply_kill_enabled: bool,
    /// 启动时自动认领 daemon 中的无主会话（docs/61 阶段 3）。
    ///
    /// 默认开启；严格 provenance、daemon generation、birth nonce 与原 leaf 锚点匹配
    /// 仍保持 fail-closed。设置页保留显式关闭入口。
    #[serde(default = "default_true")]
    pub auto_adopt_daemon_sessions: bool,
    /// 降低会话子进程的调度优先级，让 UI 永远抢得过窗格里的编译任务。
    ///
    /// 默认开启：空闲核照样跑满，不影响编译吞吐，只在争抢时让路（docs/71）。
    /// 关掉后所有会话与 CC-Panes 自身平级竞争，一个 `cargo build` 足以拖卡整机。
    #[serde(default = "default_true")]
    pub lower_session_priority: bool,
    /// agent 工作时阻止系统空闲休眠（显示器照常熄屏），全部空闲约 60 秒后释放。
    ///
    /// 功能性开关，默认开启。daemon 每轮轮询时重读 config.toml，改动无需重启。
    #[serde(default = "default_true")]
    pub keep_awake_while_working: bool,
    /// 会话 CPU 相对权重（1..=9，中性 5）。None / 5 表示不设。
    ///
    /// 刻意默认不设：目标是防失控，不是给正常工作设天花板。
    #[serde(default)]
    pub session_cpu_weight: Option<u8>,
    /// 分屏快捷键（Ctrl+\ / Ctrl+-）在终端聚焦时是否放行给终端（如 SIGQUIT）。
    /// 默认 false = 分屏优先（终端聚焦也触发分屏）；true = 恢复旧版透传行为。
    #[serde(default)]
    pub split_shortcut_passthrough: bool,
    /// 终端内联图片（OSC 1337 / iTerm inline image protocol + SIXEL，F7.4）。
    /// 默认 false = 关闭。@xterm/addon-image 仍是 beta 质量，且每个终端默认
    /// 持有 128MB 图片存储，多窗格场景内存放大明显；图片不会随休眠 VT 重放
    /// 恢复。故按可逆开关落地，前端用保守内存上限懒加载，详见 docs/105 F7.4。
    #[serde(default)]
    pub inline_images_enabled: bool,
}

/// 孤儿会话 TTL 上限：7 天
pub const MAX_DAEMON_ORPHAN_TTL_MINUTES: u32 = 7 * 24 * 60;

/// 孤儿会话 TTL 默认值：24 小时
pub const DEFAULT_DAEMON_ORPHAN_TTL_MINUTES: u32 = 24 * 60;

impl TerminalSettings {
    pub fn merge_missing_defaults(&mut self) {
        // An explicit historical default is still a user choice, not a migration marker.
        self.scrollback = self.scrollback.clamp(200, 100_000);
        if self.font_size < MIN_TERMINAL_FONT_SIZE || self.font_size > MAX_TERMINAL_FONT_SIZE {
            self.font_size = DEFAULT_TERMINAL_FONT_SIZE;
        }
        if !matches!(self.theme_mode.as_str(), "followApp" | "dark" | "light") {
            self.theme_mode = default_terminal_theme_mode();
        }
        if !matches!(self.renderer_mode.as_str(), "auto" | "webgl" | "dom") {
            self.renderer_mode = default_terminal_renderer_mode();
        }
        if !matches!(self.terminal_engine.as_str(), "xterm" | "ghostty") {
            self.terminal_engine = default_terminal_engine();
        }
        // 缓冲模式覆盖只认 strip/native；无效值整项剔除（前端对未知值也会回退默认，
        // 这里清掉是为了别让 config.toml 里积累脏值）。空表退化为 None。
        if let Some(modes) = &mut self.cli_buffer_modes {
            modes.retain(|_, mode| matches!(mode.as_str(), "strip" | "native"));
            if modes.is_empty() {
                self.cli_buffer_modes = None;
            }
        }
        // 旧默认 0 =“永不过期”已废弃：无法区分显式 0 与旧默认落盘的 0，
        // 一律升为默认 TTL；确要禁用的用户改用 daemon_orphan_reaper_disabled。
        if self.daemon_orphan_ttl_minutes == 0 {
            self.daemon_orphan_ttl_minutes = DEFAULT_DAEMON_ORPHAN_TTL_MINUTES;
        }
        if self.daemon_orphan_ttl_minutes > MAX_DAEMON_ORPHAN_TTL_MINUTES {
            self.daemon_orphan_ttl_minutes = MAX_DAEMON_ORPHAN_TTL_MINUTES;
        }
        // 越界的 CPU 权重 clamp 回合法区间而不是丢弃：手改过 config.toml 的用户
        // 不该因为写了个 0 就悄悄失去整项设置。
        if let Some(weight) = self.session_cpu_weight {
            self.session_cpu_weight = Some(weight.clamp(
                crate::models::resource_policy::CPU_WEIGHT_MIN,
                crate::models::resource_policy::CPU_WEIGHT_MAX,
            ));
        }
    }

    /// 汇成 PTY 层消费的资源策略。
    pub fn resource_policy(&self) -> crate::models::SessionResourcePolicy {
        crate::models::SessionResourcePolicy {
            lower_priority: self.lower_session_priority,
            cpu_weight: self.session_cpu_weight,
            // 效率模式不做默认策略：EcoQoS 逐进程下发、后生子进程不继承，只在用户点
            // "效率模式"或 W8 拿槽时按需开。
            eco_qos: false,
            // 通知水位由 create_session 按 [performance] 与物理内存现算，不在这里。
            memory_notify_bytes: None,
        }
    }
}

fn default_terminal_theme_mode() -> String {
    "followApp".to_string()
}

fn default_terminal_renderer_mode() -> String {
    "auto".to_string()
}

fn default_terminal_engine() -> String {
    "xterm".to_string()
}

fn default_daemon_enabled() -> bool {
    true
}

fn default_daemon_orphan_ttl_minutes() -> u32 {
    DEFAULT_DAEMON_ORPHAN_TTL_MINUTES
}

fn deserialize_bool_default_true<'de, D>(deserializer: D) -> Result<bool, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(value.as_bool().unwrap_or(true))
}

impl Default for TerminalSettings {
    fn default() -> Self {
        Self {
            font_size: DEFAULT_TERMINAL_FONT_SIZE,
            font_family: "\"Maple Mono NF CN\", \"Maple Mono\", \"Cascadia Code\", \"Cascadia Mono\", \"JetBrains Mono\", Consolas, \"Sarasa Mono SC\", \"Microsoft YaHei UI\", \"PingFang SC\", monospace".to_string(),
            cursor_style: "block".to_string(),
            cursor_blink: false,
            cursor_color: None,
            cursor_accent: None,
            selection_background: None,
            selection_foreground: None,
            auto_close_completed_tasks: false,
            scrollback: crate::constants::terminal::DEFAULT_SCROLLBACK,
            theme_mode: default_terminal_theme_mode(),
            renderer_mode: default_terminal_renderer_mode(),
            terminal_engine: default_terminal_engine(),
            cli_buffer_modes: None,
            show_context_usage: true,
            auto_trust_registered_projects: false,
            show_status_bar: true,
            task_queue_enabled: true,
            path_links_enabled: true,
            shell: None,
            disable_conpty_sanitize: None,
            resume_id_backfill_enabled: None,
            daemon_enabled: true,
            daemon_orphan_ttl_minutes: default_daemon_orphan_ttl_minutes(),
            daemon_orphan_reaper_disabled: false,
            snapshot_apply_kill_enabled: false,
            auto_adopt_daemon_sessions: true,
            lower_session_priority: true,
            keep_awake_while_working: true,
            session_cpu_weight: None,
            split_shortcut_passthrough: false,
            inline_images_enabled: false,
        }
    }
}
