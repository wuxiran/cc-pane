//! Orchestrator（HTTP+MCP server）相关设置。
//!
//! 从 `models::settings` 拆出：settings.rs 已触到行数棘轮上限
//! （`cc-panes-core/tests/line_ratchet.rs`），新增设置项一律往外拆而不是继续堆。
//! 仍由 `models::settings` 重导出，调用方 import 路径不变。

use serde::{Deserialize, Serialize};

/// Orchestrator（HTTP+MCP server）网络绑定与 agent 行为设置
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OrchestratorSettings {
    /// "auto"：默认只绑回环，检测到 WSL 使用信号时绑全网卡（WSL 内 CLI 需回连宿主）
    /// "loopback"：始终 127.0.0.1；"all"：始终 0.0.0.0
    #[serde(default = "default_orchestrator_bind_mode")]
    pub bind_mode: String,
    /// 允许 MCP agent 创建、绑定或显式启动带危险权限参数的 YOLO profile。
    /// 默认关闭，避免老配置升级后扩大 agent 权限面。
    #[serde(default)]
    pub allow_mcp_yolo_profiles: bool,
    /// agent（leader）启动任务时，界面是否跟随跳到目标布局。
    ///
    /// 默认关闭：leader 每派一个 worker 就把用户从当前布局弹回去是最招人烦的行为。
    /// 关闭时 worker 仍正常建在目标布局，只是不抢当前视图（前端改发一条可跳转的提示，
    /// 见 `web/hooks/useOrchestratorListener.ts`）。
    #[serde(default)]
    pub follow_agent_launch: bool,
    /// 挂在 leader 下的 Claude worker 弹权限请求时，先交给 leader 审（批准 / 拒绝并说明），
    /// leader 2 分钟内没回再照常弹给用户（docs/120）。默认关闭：开启等于让 agent 替你批权限。
    #[serde(default)]
    pub leader_reviews_worker_permissions: bool,
    /// 编排宿主租约（docs/123 §5.2，route B S1）是否「强制」。S1 只申请、心跳、释放并记日志，
    /// 开与关都**不拦截**任何编排行为；开启只把租约冲突提到 warn。S4 / S8 起才按它放行 / 拦截。
    #[serde(default)]
    pub lease_enforce: bool,
    /// 编排宿主（docs/123 §8 S7 / S8）。`"desktop"`（默认）：桌面自己当宿主，行为同今天；
    /// `"auto"`：桌面经 control WS 注册成 UI 提供者，由选举决定宿主。
    #[serde(default = "default_orchestrator_host")]
    pub host: String,
    /// Each background capability is opt-in. Deserializing an older settings
    /// file must not enable unattended access or register a login item.
    #[serde(default, skip_serializing_if = "BackgroundSettings::is_default")]
    pub background: BackgroundSettings,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct BackgroundSettings {
    pub acp: bool,
    pub bots: bool,
    pub automations: bool,
    pub im: bool,
    pub shared_mcp: bool,
    pub heavy_jobs: bool,
    pub login_startup: bool,
    pub mesh_discovery: bool,
    pub remote_approval: bool,
    pub prepared_engines: bool,
    /// Let the daemon own the Web companion, so it keeps running (and starts
    /// at daemon boot) without the desktop. `webAccess.enabled` defaults to
    /// true and is written by every settings save, so it is never this grant.
    pub web: bool,
}

/// Only preferences edited in the local settings panel are authoritative.
/// Unrelated saves carry no patch, even if the window has a stale full draft.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BackgroundChanges {
    pub host: Option<String>,
    pub daemon_enabled: Option<bool>,
    pub acp: Option<bool>,
    pub bots: Option<bool>,
    pub automations: Option<bool>,
    pub im: Option<bool>,
    pub shared_mcp: Option<bool>,
    pub heavy_jobs: Option<bool>,
    pub login_startup: Option<bool>,
    pub mesh_discovery: Option<bool>,
    pub remote_approval: Option<bool>,
    pub prepared_engines: Option<bool>,
    pub web: Option<bool>,
}

impl BackgroundChanges {
    pub(crate) fn apply(self, settings: &mut super::settings::AppSettings) -> anyhow::Result<()> {
        if let Some(host) = self.host {
            anyhow::ensure!(
                matches!(host.as_str(), "desktop" | "auto"),
                "Invalid host mode"
            );
            settings.orchestrator.host = host;
        }
        if let Some(enabled) = self.daemon_enabled {
            settings.terminal.daemon_enabled = enabled;
        }
        let background = &mut settings.orchestrator.background;
        if let Some(enabled) = self.acp {
            background.acp = enabled;
        }
        if let Some(enabled) = self.bots {
            background.bots = enabled;
        }
        if let Some(enabled) = self.automations {
            background.automations = enabled;
        }
        if let Some(enabled) = self.im {
            background.im = enabled;
        }
        if let Some(enabled) = self.shared_mcp {
            background.shared_mcp = enabled;
        }
        if let Some(enabled) = self.heavy_jobs {
            background.heavy_jobs = enabled;
        }
        if let Some(enabled) = self.login_startup {
            background.login_startup = enabled;
        }
        if let Some(enabled) = self.mesh_discovery {
            background.mesh_discovery = enabled;
        }
        if let Some(enabled) = self.remote_approval {
            background.remote_approval = enabled;
        }
        if let Some(enabled) = self.prepared_engines {
            background.prepared_engines = enabled;
        }
        if let Some(enabled) = self.web {
            background.web = enabled;
        }
        Ok(())
    }
}

impl BackgroundSettings {
    fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// Preserve the original process flags, including an explicit disable.
    /// Login registration and approval grants cannot be enabled by environment.
    pub fn effective(self) -> Self {
        self.resolve(|key| std::env::var_os(key).map(|v| v == "1"))
    }

    fn resolve(mut self, read: impl Fn(&str) -> Option<bool>) -> Self {
        use crate::services::automation_service::DAEMON_AUTOMATIONS_ENV;
        for (key, field) in [
            ("CC_PANES_DAEMON_ACP", &mut self.acp),
            ("CC_PANES_DAEMON_BOTS", &mut self.bots),
            (DAEMON_AUTOMATIONS_ENV, &mut self.automations),
            ("CC_PANES_DAEMON_IM", &mut self.im),
            ("CC_PANES_DAEMON_SHARED_MCP", &mut self.shared_mcp),
            ("CC_PANES_DAEMON_HEAVY_JOBS", &mut self.heavy_jobs),
            ("CC_PANES_DAEMON_MESH_DISCOVERY", &mut self.mesh_discovery),
            (
                "CC_PANES_DAEMON_PREPARED_ENGINES",
                &mut self.prepared_engines,
            ),
        ] {
            if let Some(value) = read(key) {
                *field = value;
            }
        }
        self
    }
}

impl Default for OrchestratorSettings {
    fn default() -> Self {
        Self {
            bind_mode: default_orchestrator_bind_mode(),
            allow_mcp_yolo_profiles: false,
            follow_agent_launch: false,
            leader_reviews_worker_permissions: false,
            lease_enforce: false,
            host: default_orchestrator_host(),
            background: BackgroundSettings::default(),
        }
    }
}

impl OrchestratorSettings {
    pub fn merge_missing_defaults(&mut self) {
        if !matches!(self.bind_mode.as_str(), "auto" | "loopback" | "all") {
            self.bind_mode = default_orchestrator_bind_mode();
        }
        if !matches!(self.host.as_str(), ORCHESTRATOR_HOST_DESKTOP | "auto") {
            self.host = default_orchestrator_host();
        }
    }

    /// 桌面是否自己当编排宿主（不注册 UI 提供者）。按 [`Self::effective_host_mode`]，
    /// 即环境变量 `CC_PANES_ORCHESTRATOR_HOST` 覆盖设置。
    pub fn desktop_is_host(&self) -> bool {
        self.effective_host_mode() == OrchestratorHostMode::Desktop
    }

    /// 生效的宿主开关（docs/123 §8 S8 行）：合法的环境变量 `CC_PANES_ORCHESTRATOR_HOST`
    /// 覆盖设置 `orchestrator.host`；桌面和 daemon 用同一个规则。
    pub fn effective_host_mode(&self) -> OrchestratorHostMode {
        self.host_mode_with_env(std::env::var(ORCHESTRATOR_HOST_ENV).ok().as_deref())
    }

    /// [`Self::effective_host_mode`] 的纯函数版本：环境变量的值由调用方给（测试不受
    /// 进程环境影响）。
    pub fn host_mode_with_env(&self, env: Option<&str>) -> OrchestratorHostMode {
        resolve_orchestrator_host_mode(&self.host, env)
    }
}

/// 覆盖 `orchestrator.host` 的环境变量。
pub const ORCHESTRATOR_HOST_ENV: &str = "CC_PANES_ORCHESTRATOR_HOST";

/// 编排宿主开关（docs/123 §8 S8 行）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OrchestratorHostMode {
    /// 桌面自己当宿主，行为同今天（默认）。
    Desktop,
    /// 由选举决定：daemon 有资格时 daemon 当，桌面注册成 UI 提供者。
    Auto,
}

impl OrchestratorHostMode {
    fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            ORCHESTRATOR_HOST_DESKTOP => Some(Self::Desktop),
            "auto" => Some(Self::Auto),
            _ => None,
        }
    }
}

/// 纯函数：环境变量值合法（`desktop` / `auto`，大小写、首尾空白不计）就用它，否则用设置值；
/// 设置值也不合法时回落 `desktop`（与 `merge_missing_defaults` 一致）。
pub fn resolve_orchestrator_host_mode(setting: &str, env: Option<&str>) -> OrchestratorHostMode {
    env.and_then(OrchestratorHostMode::parse)
        .or_else(|| OrchestratorHostMode::parse(setting))
        .unwrap_or(OrchestratorHostMode::Desktop)
}

const ORCHESTRATOR_HOST_DESKTOP: &str = "desktop";

fn default_orchestrator_host() -> String {
    ORCHESTRATOR_HOST_DESKTOP.to_string()
}

fn default_orchestrator_bind_mode() -> String {
    "auto".to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn background_is_opt_in_and_round_trips_without_creating_grants() {
        let old: OrchestratorSettings = toml::from_str("host='auto'").unwrap();
        assert!(old.background.is_default());
        assert!(!toml::to_string(&old).unwrap().contains("background"));
        let selected: OrchestratorSettings = serde_json::from_value(serde_json::json!({
            "background":{"im":true,"sharedMcp":true,"heavyJobs":true,"preparedEngines":true}
        }))
        .unwrap();
        let stored = toml::to_string(&selected).unwrap();
        let restored = toml::from_str::<OrchestratorSettings>(&stored)
            .unwrap()
            .background;
        assert_eq!(restored, selected.background);
        assert!(
            restored.im && restored.shared_mcp && restored.heavy_jobs && restored.prepared_engines
        );
        assert!(!restored.acp && !restored.login_startup && !restored.remote_approval);
        let effective = restored.resolve(|key| match key {
            "CC_PANES_DAEMON_SHARED_MCP" => Some(false),
            "CC_PANES_DAEMON_BOTS" => Some(true),
            _ => None,
        });
        assert!(effective.bots && effective.im && !effective.shared_mcp);
        assert!(restored.shared_mcp && !restored.bots);
        let forced = BackgroundSettings::default().resolve(|_| Some(true));
        assert!(
            forced.mesh_discovery && forced.prepared_engines && forced.acp && forced.automations
        );
        assert!(!forced.login_startup && !forced.remote_approval);
    }

    #[test]
    fn missing_fields_fall_back_to_defaults() {
        // 老配置文件不含这些键，反序列化必须整体回落默认而不是失败
        let parsed: OrchestratorSettings = serde_json::from_str("{}").unwrap();
        assert_eq!(parsed.bind_mode, "auto");
        assert!(!parsed.allow_mcp_yolo_profiles);
        assert!(!parsed.follow_agent_launch);
        assert!(!parsed.lease_enforce);
        assert_eq!(parsed.host, "desktop");
        assert_eq!(
            parsed.host_mode_with_env(None),
            OrchestratorHostMode::Desktop
        );
    }

    #[test]
    fn lease_enforce_defaults_off_and_round_trips() {
        assert!(!OrchestratorSettings::default().lease_enforce);
        let parsed: OrchestratorSettings =
            serde_json::from_str(r#"{"leaseEnforce":true}"#).unwrap();
        assert!(parsed.lease_enforce);
        assert!(serde_json::to_string(&parsed)
            .unwrap()
            .contains("\"leaseEnforce\":true"));
    }

    #[test]
    fn orchestrator_host_round_trips_and_invalid_values_fall_back_to_desktop() {
        assert_eq!(
            OrchestratorSettings::default().host_mode_with_env(None),
            OrchestratorHostMode::Desktop
        );

        let auto: OrchestratorSettings = serde_json::from_str(r#"{"host":"auto"}"#).unwrap();
        assert_eq!(auto.host_mode_with_env(None), OrchestratorHostMode::Auto);
        assert_eq!(
            auto.host_mode_with_env(Some("desktop")),
            OrchestratorHostMode::Desktop
        );
        assert!(serde_json::to_string(&auto)
            .unwrap()
            .contains(r#""host":"auto""#));

        let mut bogus: OrchestratorSettings = serde_json::from_str(r#"{"host":"daemon"}"#).unwrap();
        bogus.merge_missing_defaults();
        assert_eq!(bogus.host, "desktop");
    }

    #[test]
    fn env_overrides_the_host_setting_only_with_a_valid_value() {
        use OrchestratorHostMode::{Auto, Desktop};
        assert_eq!(resolve_orchestrator_host_mode("desktop", None), Desktop);
        assert_eq!(resolve_orchestrator_host_mode("auto", None), Auto);
        assert_eq!(
            resolve_orchestrator_host_mode("desktop", Some("auto")),
            Auto
        );
        assert_eq!(
            resolve_orchestrator_host_mode("auto", Some(" DESKTOP ")),
            Desktop
        );
        assert_eq!(resolve_orchestrator_host_mode("auto", Some("daemon")), Auto);
        assert_eq!(resolve_orchestrator_host_mode("auto", Some("")), Auto);
        assert_eq!(resolve_orchestrator_host_mode("bogus", None), Desktop);
    }

    #[test]
    fn follow_agent_launch_defaults_off_and_round_trips() {
        assert!(!OrchestratorSettings::default().follow_agent_launch);

        let parsed: OrchestratorSettings =
            serde_json::from_str(r#"{"followAgentLaunch":true}"#).unwrap();
        assert!(parsed.follow_agent_launch);

        let json = serde_json::to_string(&parsed).unwrap();
        assert!(json.contains("followAgentLaunch"));
    }

    #[test]
    fn invalid_bind_mode_is_repaired() {
        let mut settings = OrchestratorSettings {
            bind_mode: "nonsense".to_string(),
            ..Default::default()
        };
        settings.merge_missing_defaults();
        assert_eq!(settings.bind_mode, "auto");
    }
}
