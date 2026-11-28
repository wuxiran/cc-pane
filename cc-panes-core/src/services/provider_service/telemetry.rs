//! 「设置 → 隐私 → 统一关闭 Agent 遥测」：启动时要额外注入的关遥测 / 错误上报变量。
//!
//! 只对供应商的 **API key 账号** 生效；订阅登录账号（[`AccountKind::Login`]）和「系统默认」
//! 一律不注入——不碰登录账号的启动环境。变量名均来自各 CLI 官方文档 / 发行包内置文档：
//!
//! - Claude Code：`DISABLE_TELEMETRY`、`DISABLE_ERROR_REPORTING`（官方 settings 文档的环境变量表）。
//!   不用 `CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC`：它还会关自动更新等，超出「遥测」范围。
//! - Gemini CLI：`GEMINI_TELEMETRY_ENABLED=false`（docs/reference/configuration.md）。
//!   使用统计（`privacy.usageStatisticsEnabled`）只能在 settings.json 里关，没有环境变量。
//! - Grok（xAI 官方 CLI）：`GROK_TELEMETRY_ENABLED=false` + `DISABLE_TELEMETRY` +
//!   `DISABLE_ERROR_REPORTING`（随包文档 Configuration → Telemetry）。
//!
//! Codex 只有 config.toml 的 `analytics.enabled`，没有环境变量，不在此表。

use crate::models::provider::{AccountKind, SYSTEM_PROVIDER_ID};
use crate::models::settings::PrivacySettings;

/// 构建启动环境时的附加选项（来自用户设置）。默认值 = 什么都不加。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LaunchEnvOptions {
    /// 「统一关闭 Agent 遥测」开关。
    pub disable_telemetry: bool,
    /// 「脱敏网关」开关（docs/117）：只影响预览里地址行的展示；启动路径另有网关接入。
    pub redact_gateway: bool,
}

impl LaunchEnvOptions {
    pub fn from_privacy(privacy: &PrivacySettings) -> Self {
        Self {
            disable_telemetry: privacy.disable_telemetry,
            redact_gateway: privacy.redact_gateway,
        }
    }
}

const CLAUDE_OPT_OUT: &[(&str, &str)] =
    &[("DISABLE_TELEMETRY", "1"), ("DISABLE_ERROR_REPORTING", "1")];
const GEMINI_OPT_OUT: &[(&str, &str)] = &[("GEMINI_TELEMETRY_ENABLED", "false")];
const GROK_OPT_OUT: &[(&str, &str)] = &[
    ("GROK_TELEMETRY_ENABLED", "false"),
    ("DISABLE_TELEMETRY", "1"),
    ("DISABLE_ERROR_REPORTING", "1"),
];

/// 某个 CLI 官方的关遥测变量；没有已确认的环境变量机制时返回空。
pub fn telemetry_opt_out_vars(cli_tool: &str) -> &'static [(&'static str, &'static str)] {
    match cli_tool {
        "claude" => CLAUDE_OPT_OUT,
        "gemini" => GEMINI_OPT_OUT,
        "grok" => GROK_OPT_OUT,
        _ => &[],
    }
}

/// 这次启动该注入的关遥测变量。纯函数：开关关、系统默认、非 API key 账号都返回空。
pub fn telemetry_env_for_launch(
    options: LaunchEnvOptions,
    provider_id: &str,
    account_kind: AccountKind,
    cli_tool: &str,
) -> &'static [(&'static str, &'static str)] {
    if !options.disable_telemetry
        || provider_id == SYSTEM_PROVIDER_ID
        || account_kind != AccountKind::ApiKey
    {
        return &[];
    }
    telemetry_opt_out_vars(cli_tool)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ON: LaunchEnvOptions = LaunchEnvOptions {
        disable_telemetry: true,
        redact_gateway: false,
    };

    #[test]
    fn off_switch_injects_nothing() {
        let off = LaunchEnvOptions::default();
        assert!(telemetry_env_for_launch(off, "p1", AccountKind::ApiKey, "claude").is_empty());
    }

    #[test]
    fn api_key_account_gets_cli_specific_vars() {
        let claude = telemetry_env_for_launch(ON, "p1", AccountKind::ApiKey, "claude");
        assert_eq!(claude, CLAUDE_OPT_OUT);
        assert!(!claude
            .iter()
            .any(|(name, _)| *name == "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC"));
        assert_eq!(
            telemetry_env_for_launch(ON, "p1", AccountKind::ApiKey, "gemini"),
            GEMINI_OPT_OUT
        );
        assert_eq!(
            telemetry_env_for_launch(ON, "p1", AccountKind::ApiKey, "grok"),
            GROK_OPT_OUT
        );
    }

    #[test]
    fn login_account_and_system_default_are_never_touched() {
        for cli in ["claude", "gemini", "grok", "codex"] {
            assert!(telemetry_env_for_launch(ON, "p1", AccountKind::Login, cli).is_empty());
            assert!(
                telemetry_env_for_launch(ON, SYSTEM_PROVIDER_ID, AccountKind::ApiKey, cli)
                    .is_empty()
            );
        }
    }

    #[test]
    fn clis_without_confirmed_env_mechanism_are_skipped() {
        for cli in ["codex", "opencode", "kimi", "cursor", "pi", "unknown"] {
            assert!(telemetry_env_for_launch(ON, "p1", AccountKind::ApiKey, cli).is_empty());
        }
    }

    #[test]
    fn options_follow_privacy_settings() {
        let privacy = PrivacySettings {
            disable_telemetry: true,
            ..PrivacySettings::default()
        };
        assert_eq!(LaunchEnvOptions::from_privacy(&privacy), ON);
        assert_eq!(
            LaunchEnvOptions::from_privacy(&PrivacySettings::default()),
            LaunchEnvOptions::default()
        );
    }
}
