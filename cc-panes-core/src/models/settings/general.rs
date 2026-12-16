//! 通用、更新提示与功能提示设置。

use super::default_true;
use serde::{Deserialize, Serialize};

/// Agent 默认浏览器
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AgentBrowser {
    /// CC-Panes 内置浏览器（core MCP 的 open_browser_tab / browser_* 工具）
    #[default]
    Builtin,
    /// ego lite 浏览器（https://lite.ego.app ，通过 `ego-browser` skill + 同名命令驱动）
    Ego,
}

/// 搜索范围
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub enum SearchScope {
    #[default]
    Workspace,
    FullDisk,
}

/// 通用设置
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GeneralSettings {
    #[serde(default = "default_close_to_tray")]
    pub close_to_tray: bool,
    pub auto_start: bool,
    pub language: String,
    #[serde(default)]
    pub data_dir: Option<String>,
    /// 记忆库文件路径；空则用 `<data_dir>/memory.db`。
    /// 记忆是用户知识，不该被 dev / release 的数据目录切成两份，dev 常把它指到正式库。
    #[serde(default)]
    pub memory_db_path: Option<String>,
    #[serde(default)]
    pub search_scope: SearchScope,
    /// 日志级别: "error" | "warn" | "info" | "debug" | "trace"
    #[serde(default = "default_log_level")]
    pub log_level: String,
    /// 新手引导是否已完成
    #[serde(default = "default_true")]
    pub onboarding_completed: bool,
    /// 默认 CLI 工具（用于自我对话等场景）: "claude" | "codex"
    #[serde(default = "default_cli_tool")]
    pub default_cli_tool: String,
    /// 页面顶部显示的常用启动项
    #[serde(default = "default_launch_favorites")]
    pub launch_favorites: Vec<String>,
    /// 工作空间右键菜单中隐藏非常用启动项
    #[serde(default)]
    pub hide_non_favorite_launch_actions: bool,
    /// 禁用 WSL 用量统计扫描（禁用后启动/定时/手动刷新都不再触碰 \\wsl$ 与 wsl.exe）
    #[serde(default)]
    pub disable_wsl_usage_scan: bool,
    /// 是否在状态栏显示整机 CPU 与内存占用。
    #[serde(default = "default_true")]
    pub show_system_resources: bool,
    /// 托盘菜单是否显示会话状态摘要与待处理会话区。
    #[serde(default = "default_true")]
    pub tray_show_session_status: bool,
    /// 托盘菜单待处理会话区最大条数。
    #[serde(default = "default_tray_max_pending_entries")]
    pub tray_max_pending_entries: u8,
    /// 托盘 tooltip 是否附带会话状态摘要。
    #[serde(default = "default_true")]
    pub tray_tooltip_summary: bool,
    /// 退出前（仍有运行会话时）是否需要前端确认。
    #[serde(default = "default_true")]
    pub tray_confirm_quit: bool,
    /// Agent 做浏览器任务时优先用哪个浏览器：CC-Panes 内置 / ego lite（`ego-browser` skill）。
    /// 只改 core MCP 给 Agent 的使用说明，两套工具都保留；新会话生效。
    #[serde(default)]
    pub agent_browser: AgentBrowser,
}

/// 应用版本更新提示设置。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateSettings {
    #[serde(default = "default_true")]
    pub notify_enabled: bool,
    #[serde(default)]
    pub skipped_version: Option<String>,
    #[serde(default)]
    pub last_notified_at: Option<String>,
}

/// 低频功能提示设置。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TipsSettings {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub last_shown_at: Option<String>,
    #[serde(default)]
    pub seen: Vec<String>,
    #[serde(default)]
    pub tried: Vec<String>,
    #[serde(default)]
    pub dismiss_run: u32,
    #[serde(default)]
    pub session_count: u32,
}

fn default_cli_tool() -> String {
    "claude".to_string()
}

fn default_close_to_tray() -> bool {
    !cfg!(target_os = "linux")
}

fn default_launch_favorites() -> Vec<String> {
    // 与前端 launchMenu.ts getDefaultSidebarFavoriteLaunchActionIds() 对齐。
    // 旧值 claude-local/codex-local 仅由前端 normalizeSidebarFavoriteLaunchActionIds()
    // 作为 legacy 兜底迁移，不再作为后端默认。
    vec![
        "terminal-default".to_string(),
        "claude-default".to_string(),
        "codex-default".to_string(),
    ]
}

fn default_log_level() -> String {
    "info".to_string()
}

fn default_tray_max_pending_entries() -> u8 {
    5
}

impl Default for GeneralSettings {
    fn default() -> Self {
        Self {
            close_to_tray: default_close_to_tray(),
            auto_start: false,
            language: "zh-CN".to_string(),
            data_dir: None,
            memory_db_path: None,
            search_scope: SearchScope::default(),
            log_level: default_log_level(),
            onboarding_completed: false,
            default_cli_tool: default_cli_tool(),
            launch_favorites: default_launch_favorites(),
            // 新装用户默认收起非常用启动项（只见收藏的几条）。字段上的
            // #[serde(default)] 保持 false：老 config.toml 缺该键时行为不变。
            hide_non_favorite_launch_actions: true,
            disable_wsl_usage_scan: false,
            show_system_resources: true,
            tray_show_session_status: true,
            tray_max_pending_entries: default_tray_max_pending_entries(),
            tray_tooltip_summary: true,
            tray_confirm_quit: true,
            agent_browser: AgentBrowser::default(),
        }
    }
}

impl Default for UpdateSettings {
    fn default() -> Self {
        Self {
            notify_enabled: true,
            skipped_version: None,
            last_notified_at: None,
        }
    }
}

impl Default for TipsSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            last_shown_at: None,
            seen: Vec::new(),
            tried: Vec::new(),
            dismiss_run: 0,
            session_count: 0,
        }
    }
}
