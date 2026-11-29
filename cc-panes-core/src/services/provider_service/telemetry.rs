//! 「设置 → 隐私 → 统一关闭 Agent 遥测」：启动时要额外注入的关遥测 / 错误上报变量。
//!
//! 只对供应商的 **API key 账号、且这次确实带着 key** 生效（与脱敏网关 docs/117 §1 同口径）：
//! 订阅登录账号（[`AccountKind::Login`]）、「系统默认」、以及「API key 账号但没填 key、实际落回
//! CLI 自己的登录」一律不注入——不碰登录态的启动环境。机制均来自各 CLI 官方文档 / 发行包内置文档：
//!
//! - Claude Code：`DISABLE_TELEMETRY`、`DISABLE_ERROR_REPORTING`（官方 settings 文档的环境变量表）。
//!   不用 `CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC`：它还会关自动更新等，超出「遥测」范围。
//! - Gemini CLI：`GEMINI_TELEMETRY_ENABLED=false`（docs/reference/configuration.md），只关
//!   OpenTelemetry。使用统计（`privacy.usageStatisticsEnabled`）只能在 settings.json 里关，没有
//!   环境变量；系统级 settings 覆盖（`GEMINI_CLI_SYSTEM_SETTINGS_PATH`）会顶掉管理员下发的系统
//!   配置，不安全，所以不做，界面文案让用户自己去 Gemini 设置里关。
//! - Grok（xAI 官方 CLI）：`GROK_TELEMETRY_ENABLED=false` + `DISABLE_TELEMETRY` +
//!   `DISABLE_ERROR_REPORTING`（随包文档 Configuration → Telemetry）。
//! - Codex：没有环境变量，只有 config 的 `analytics.enabled`。由适配器按
//!   [`ProviderLaunchEnv::telemetry_opt_out`](super::ProviderLaunchEnv) 追加
//!   `-c analytics.enabled=false`（与供应商覆盖同一个 `-c` 机制），不在本表。
//!
//! 都是启动参数 / 环境：daemon 模式下由 daemon 拼启动命令，daemon 换代后的新会话才生效。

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

/// 「这次确实带着 API key」：账号自己的密钥非空，或供应商 / 账号上填了非空的密钥类变量
/// （`*_API_KEY` / `*_AUTH_TOKEN`）。API key 账号两者都没有时，CLI 会落回自己的登录。
pub fn launch_carries_api_key<'a>(
    api_key: Option<&str>,
    mut vars: impl Iterator<Item = (&'a str, &'a str)>,
) -> bool {
    api_key.is_some_and(|key| !key.trim().is_empty())
        || vars.any(|(name, value)| {
            (name.ends_with("_API_KEY") || name.ends_with("_AUTH_TOKEN"))
                && !value.trim().is_empty()
        })
}

/// 这次启动是否该关遥测。纯函数：开关关、系统默认、非 API key 账号、没带 key 都是 false。
pub fn telemetry_opt_out_applies(
    options: LaunchEnvOptions,
    provider_id: &str,
    account_kind: AccountKind,
    carries_api_key: bool,
) -> bool {
    options.disable_telemetry
        && provider_id != SYSTEM_PROVIDER_ID
        && account_kind == AccountKind::ApiKey
        && carries_api_key
}

/// 这次启动该注入的关遥测变量（不适用时返回空）。
pub fn telemetry_env_for_launch(
    options: LaunchEnvOptions,
    provider_id: &str,
    account_kind: AccountKind,
    carries_api_key: bool,
    cli_tool: &str,
) -> &'static [(&'static str, &'static str)] {
    if !telemetry_opt_out_applies(options, provider_id, account_kind, carries_api_key) {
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
        assert!(
            telemetry_env_for_launch(off, "p1", AccountKind::ApiKey, true, "claude").is_empty()
        );
    }

    #[test]
    fn api_key_account_gets_cli_specific_vars() {
        let claude = telemetry_env_for_launch(ON, "p1", AccountKind::ApiKey, true, "claude");
        assert_eq!(claude, CLAUDE_OPT_OUT);
        assert!(!claude
            .iter()
            .any(|(name, _)| *name == "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC"));
        assert_eq!(
            telemetry_env_for_launch(ON, "p1", AccountKind::ApiKey, true, "gemini"),
            GEMINI_OPT_OUT
        );
        assert_eq!(
            telemetry_env_for_launch(ON, "p1", AccountKind::ApiKey, true, "grok"),
            GROK_OPT_OUT
        );
    }

    #[test]
    fn login_account_and_system_default_are_never_touched() {
        for cli in ["claude", "gemini", "grok", "codex"] {
            assert!(telemetry_env_for_launch(ON, "p1", AccountKind::Login, true, cli).is_empty());
            assert!(telemetry_env_for_launch(
                ON,
                SYSTEM_PROVIDER_ID,
                AccountKind::ApiKey,
                true,
                cli
            )
            .is_empty());
        }
    }

    #[test]
    fn clis_without_confirmed_env_mechanism_are_skipped() {
        for cli in ["codex", "opencode", "kimi", "cursor", "pi", "unknown"] {
            assert!(telemetry_env_for_launch(ON, "p1", AccountKind::ApiKey, true, cli).is_empty());
        }
    }

    #[test]
    fn api_key_account_without_a_key_is_left_alone() {
        assert!(
            telemetry_env_for_launch(ON, "p1", AccountKind::ApiKey, false, "claude").is_empty()
        );
        assert!(!telemetry_opt_out_applies(
            ON,
            "p1",
            AccountKind::ApiKey,
            false
        ));
        assert!(telemetry_opt_out_applies(
            ON,
            "p1",
            AccountKind::ApiKey,
            true
        ));
    }

    #[test]
    fn carries_api_key_checks_account_key_and_key_vars() {
        let none = std::iter::empty();
        assert!(launch_carries_api_key(Some("sk-x"), none));
        assert!(!launch_carries_api_key(Some("  "), std::iter::empty()));
        assert!(!launch_carries_api_key(None, std::iter::empty()));
        assert!(launch_carries_api_key(
            None,
            [("ANTHROPIC_AUTH_TOKEN", "tok")].into_iter()
        ));
        assert!(launch_carries_api_key(
            None,
            [("GEMINI_API_KEY", "k")].into_iter()
        ));
        assert!(!launch_carries_api_key(
            None,
            [("OPENAI_API_KEY", " ")].into_iter()
        ));
        assert!(!launch_carries_api_key(
            None,
            [("HTTPS_PROXY", "http://x")].into_iter()
        ));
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
