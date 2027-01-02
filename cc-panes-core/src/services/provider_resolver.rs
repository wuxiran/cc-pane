use crate::models::provider::{AccountKind, Provider, ProviderAccount, ProviderModel};
use crate::models::{CliTool, LaunchProviderSelection};
use crate::utils::error::{AppError, AppResult};
use crate::utils::LaunchRuntime;
use cc_cli_adapters::CliToolRegistry;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ProviderMode {
    Native,
    Managed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ProviderSource {
    Request,
    LaunchProfile,
    LegacyWorkspace,
    DefaultProvider,
    Native,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ModelSource {
    Request,
    LaunchProfile,
    ProviderDefault,
    NativeDefault,
}

impl ModelSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Request => "request",
            Self::LaunchProfile => "launchProfile",
            Self::ProviderDefault => "providerDefault",
            Self::NativeDefault => "nativeDefault",
        }
    }
}

#[derive(Debug, Clone)]
pub struct ProviderResolutionInput<'a> {
    pub cli_tool: CliTool,
    pub selection: LaunchProviderSelection,
    pub requested_provider_id: Option<&'a str>,
    pub requested_model_id: Option<&'a str>,
    pub profile_provider_id: Option<&'a str>,
    pub profile_model_id: Option<&'a str>,
    pub workspace_provider_id: Option<&'a str>,
    /// 账号跟着它所属的那一层供应商走：请求里的账号只对请求里的供应商生效，
    /// 运行配置 / 工作空间同理。都没指定时用供应商的默认账号。
    pub requested_account_id: Option<&'a str>,
    pub profile_account_id: Option<&'a str>,
    pub workspace_account_id: Option<&'a str>,
    /// 当前 CLI 工具自己的持久化默认 Provider id。
    pub default_provider_id: Option<&'a str>,
    pub adapter_options: Option<&'a HashMap<String, serde_json::Value>>,
}

#[derive(Debug, Clone)]
pub struct ResolvedProviderPlan {
    pub mode: ProviderMode,
    pub selection: LaunchProviderSelection,
    pub source: ProviderSource,
    pub provider: Option<Provider>,
    /// 实际使用的账号（托管模式下总是有值：指定的账号或供应商的默认账号）。
    pub account_id: Option<String>,
    pub model_id: Option<String>,
    pub model_label: Option<String>,
    pub model_default_effort: Option<String>,
    pub model_source: ModelSource,
}

impl ResolvedProviderPlan {
    pub fn apply_model_adapter_defaults(
        &self,
        adapter_options: &mut HashMap<String, serde_json::Value>,
    ) {
        if adapter_options.contains_key("effort") {
            return;
        }
        if let Some(effort) = self.model_default_effort.as_ref() {
            adapter_options.insert(
                "effort".to_string(),
                serde_json::Value::String(effort.clone()),
            );
        }
    }
}

/// 托管供应商启动前要清掉的继承变量（适配器声明，docs/124）；普通终端不清。
pub fn managed_provider_conflict_env_keys(cli_tool: CliTool) -> &'static [&'static str] {
    cc_cli_adapters::descriptor_for(cli_tool.as_id())
        .map_or(&[], |cli| cli.provider_env.conflict_vars)
}

pub fn resolve_provider_plan(
    input: ProviderResolutionInput<'_>,
    providers: &[Provider],
    registry: &CliToolRegistry,
) -> AppResult<ResolvedProviderPlan> {
    let selection = effective_selection(&input);
    let requested = normalize_id(input.requested_provider_id);
    let profile = normalize_id(input.profile_provider_id);
    let workspace = normalize_id(input.workspace_provider_id);
    // 原生模式（不托管 Provider）下，请求里点名的模型原样交给 CLI（`--model` 等），
    // 不能丢：派工指定了模型却跑成 CLI 默认模型，是实打实的错配。没有 Provider 模型表
    // 可校验，由 CLI 自己认模型名。请求同时点名了某个托管 Provider 时，这个模型 id
    // 属于那个 Provider 的模型表（可能是网关专用名），原生启动时不透传。
    let native_model = normalize_id(input.requested_model_id).filter(|_| {
        requested.is_none() || requested == Some(crate::models::provider::SYSTEM_PROVIDER_ID)
    });

    if selection == LaunchProviderSelection::None {
        return Ok(native_plan(native_model));
    }
    if requested == Some(crate::models::provider::SYSTEM_PROVIDER_ID) {
        return Ok(native_plan(native_model));
    }

    if input.cli_tool == CliTool::None {
        if selection == LaunchProviderSelection::Explicit {
            return Err(provider_error(
                "PROVIDER_UNSUPPORTED",
                "Plain shell sessions do not support managed providers",
                input.cli_tool,
                requested,
            ));
        }
        return Ok(native_plan(None));
    }

    let selected = match selection {
        LaunchProviderSelection::None => unreachable!("handled above"),
        LaunchProviderSelection::Explicit => {
            let id = requested.ok_or_else(|| {
                provider_error(
                    "PROVIDER_REQUIRED",
                    "Managed provider mode requires a provider id",
                    input.cli_tool,
                    None,
                )
            })?;
            Some((id, ProviderSource::Request))
        }
        LaunchProviderSelection::Inherit => requested
            .map(|id| (id, ProviderSource::Request))
            .or_else(|| profile.map(|id| (id, ProviderSource::LaunchProfile)))
            .or_else(|| workspace.map(|id| (id, ProviderSource::LegacyWorkspace)))
            .or_else(|| {
                compatible_default_provider_id(
                    input.default_provider_id,
                    providers,
                    input.cli_tool,
                    registry,
                )
                .map(|id| (id, ProviderSource::DefaultProvider))
            }),
    };

    let Some((provider_id, source)) = selected else {
        return Ok(ResolvedProviderPlan {
            selection,
            ..native_plan(native_model)
        });
    };
    if provider_id == crate::models::provider::SYSTEM_PROVIDER_ID {
        return Ok(native_plan(native_model));
    }

    let provider = providers
        .iter()
        .find(|provider| provider.id == provider_id)
        .cloned()
        .ok_or_else(|| {
            provider_error(
                "PROVIDER_NOT_FOUND",
                format!("Provider '{provider_id}' was not found"),
                input.cli_tool,
                Some(provider_id),
            )
        })?;

    // 请求里点名的账号对选中的供应商都生效，不管供应商本身来自请求、运行配置、工作空间
    // 还是默认值：会话恢复 / 历史重放带回来的就是「当时实际用的账号」，供应商那一半
    // 可能是继承来的。点了名却找不到就报错，不会悄悄换成默认账号。
    let selected_account_id = normalize_id(input.requested_account_id).or(match source {
        ProviderSource::LaunchProfile => normalize_id(input.profile_account_id),
        ProviderSource::LegacyWorkspace => normalize_id(input.workspace_account_id),
        ProviderSource::Request | ProviderSource::DefaultProvider | ProviderSource::Native => None,
    });
    let account = provider
        .resolve_account(selected_account_id, input.cli_tool.as_id())
        .ok_or_else(|| {
            let mut error_params = HashMap::from([
                ("cliTool".to_string(), input.cli_tool.as_id().to_string()),
                ("providerId".to_string(), provider_id.to_string()),
            ]);
            if let Some(account_id) = selected_account_id {
                error_params.insert("accountId".to_string(), account_id.to_string());
            }
            AppError::coded_with_params(
                "PROVIDER_ACCOUNT_NOT_FOUND",
                format!(
                    "Account '{}' was not found on Provider '{provider_id}'",
                    selected_account_id.unwrap_or("<default>")
                ),
                error_params,
            )
        })?;
    let account = account.as_ref();
    let account_id = account.id.clone();

    if !super::ProviderService::managed_configuration_is_usable(&provider, account) {
        return Err(provider_error(
            "PROVIDER_CONFIG_INVALID",
            format!("Provider '{provider_id}' has no usable managed configuration"),
            input.cli_tool,
            Some(provider_id),
        ));
    }

    let adapter = registry.get(input.cli_tool.as_id()).ok_or_else(|| {
        provider_error(
            "PROVIDER_UNSUPPORTED",
            format!(
                "CLI '{}' has no registered provider adapter",
                input.cli_tool.as_id()
            ),
            input.cli_tool,
            Some(provider_id),
        )
    })?;
    let provider_type = serde_json::to_value(provider.provider_type)
        .ok()
        .and_then(|value| value.as_str().map(str::to_string))
        .unwrap_or_default();
    if account_login_mismatch(account, input.cli_tool) {
        let mut error_params = HashMap::from([
            ("cliTool".to_string(), input.cli_tool.as_id().to_string()),
            ("providerId".to_string(), provider_id.to_string()),
            ("accountId".to_string(), account_id.clone()),
        ]);
        if let Some(account_cli) = account.cli_tool.as_ref() {
            error_params.insert("accountCliTool".to_string(), account_cli.clone());
        }
        return Err(AppError::coded_with_params(
            "PROVIDER_ACCOUNT_INCOMPATIBLE",
            format!(
                "Account '{account_id}' is a login for CLI '{}' and cannot be used with CLI '{}'",
                account.cli_tool.as_deref().unwrap_or("<unknown>"),
                input.cli_tool.as_id()
            ),
            error_params,
        ));
    }
    let type_compatible = adapter.capabilities().supports_provider
        && adapter
            .capabilities()
            .compatible_provider_types
            .iter()
            .any(|compatible| compatible == &provider_type);
    if !type_compatible {
        return Err(provider_error(
            "PROVIDER_INCOMPATIBLE",
            format!(
                "Provider '{provider_id}' ({provider_type}) is not compatible with CLI '{}'",
                input.cli_tool.as_id()
            ),
            input.cli_tool,
            Some(provider_id),
        ));
    }

    let requested_model = normalize_id(input.requested_model_id);
    let profile_model = normalize_id(input.profile_model_id);
    let (selected_model_id, model_source) = if let Some(model_id) = requested_model {
        (Some(model_id), ModelSource::Request)
    } else if source == ProviderSource::LaunchProfile {
        profile_model
            .map(|model_id| (Some(model_id), ModelSource::LaunchProfile))
            .unwrap_or_else(|| {
                (
                    provider.default_model_id.as_deref(),
                    ModelSource::ProviderDefault,
                )
            })
    } else {
        (
            provider.default_model_id.as_deref(),
            ModelSource::ProviderDefault,
        )
    };
    let selected_model = selected_model_id
        .map(|model_id| {
            provider
                .models
                .iter()
                .find(|model| model.id == model_id)
                .cloned()
                .or_else(|| live_magpie_model(&provider, model_id))
                .ok_or_else(|| {
                    provider_model_error(
                        "PROVIDER_MODEL_NOT_FOUND",
                        format!(
                            "Model '{model_id}' is not configured for Provider '{provider_id}'"
                        ),
                        input.cli_tool,
                        provider_id,
                        model_id,
                    )
                })
        })
        .transpose()?;

    Ok(ResolvedProviderPlan {
        mode: ProviderMode::Managed,
        selection,
        source,
        model_id: selected_model.as_ref().map(|model| model.id.clone()),
        model_label: selected_model
            .as_ref()
            .and_then(|model| model.label.clone()),
        model_default_effort: selected_model
            .as_ref()
            .and_then(|model| model.default_effort.clone()),
        model_source: if selected_model.is_some() {
            model_source
        } else {
            ModelSource::NativeDefault
        },
        provider: Some(provider),
        account_id: Some(account_id),
    })
}

/// 指向本机 Magpie 网关的供应商：实时目录里选的 `group/<id>` / `<provider>/<model>`
/// 不必先写进模型表（只在模型表里找不到时才读 Magpie 配置判断）。
fn live_magpie_model(provider: &Provider, model_id: &str) -> Option<ProviderModel> {
    crate::services::magpie_live::accepts_live_magpie_model(provider, model_id).then(|| {
        ProviderModel {
            id: model_id.trim().to_string(),
            label: None,
            default_effort: None,
            context_window_tokens: None,
            context_size: None,
            hidden: false,
        }
    })
}

fn effective_selection(input: &ProviderResolutionInput<'_>) -> LaunchProviderSelection {
    let legacy_native_kimi = input.cli_tool == CliTool::Kimi
        && input.selection == LaunchProviderSelection::Inherit
        && input
            .adapter_options
            .and_then(|options| options.get("kimiConfigMode"))
            .and_then(serde_json::Value::as_str)
            == Some("native");
    // Pi-native provider/model values mean the profile intentionally relies on
    // Pi's own auth/configuration. Honor that intent before inherited workspace
    // and default Provider fallback, while an explicit managed selection still
    // remains authoritative.
    let pi_native_configuration = input.cli_tool == CliTool::Pi
        && input.selection == LaunchProviderSelection::Inherit
        && input.adapter_options.is_some_and(|options| {
            ["piNativeProvider", "piNativeModel"].iter().any(|key| {
                options
                    .get(*key)
                    .and_then(serde_json::Value::as_str)
                    .is_some_and(|value| !value.trim().is_empty())
            })
        });
    if legacy_native_kimi || pi_native_configuration {
        LaunchProviderSelection::None
    } else {
        input.selection
    }
}

/// 登录账号的目录在本机（「配置目录」类型指向 ccswitch JSON 文件的旧用法除外）。
fn is_local_login_dir(account: &ProviderAccount) -> bool {
    account
        .login_dir()
        .is_some_and(|dir| !std::path::Path::new(dir).is_file())
}

/// 一份运行配置在本机 / WSL / SSH 通用：运行配置或工作空间带来的登录账号若是本机目录，
/// 在 WSL / SSH 会话里自动换成能带过去的账号（供应商默认账号，否则该 CLI 的「默认登录」，
/// 即用对端 CLI 自己的登录），而不是报 `PROVIDER_LOGIN_ACCOUNT_LOCAL_ONLY`。
///
/// 请求里**点名**的账号（启动器手选、会话恢复带回的）不换：那是这一次的明确意图，
/// 照旧交给 [`validate_provider_runtime`] 报错。返回给用户看的说明（发生替换时）。
pub fn adapt_plan_for_runtime(
    plan: &mut ResolvedProviderPlan,
    runtime: LaunchRuntime,
    cli_tool: CliTool,
    account_requested: bool,
) -> Option<String> {
    if runtime == LaunchRuntime::Local || account_requested {
        return None;
    }
    if !matches!(
        plan.source,
        ProviderSource::LaunchProfile | ProviderSource::LegacyWorkspace
    ) {
        return None;
    }
    let provider = plan.provider.as_ref()?;
    let current = provider.resolve_account(plan.account_id.as_deref(), cli_tool.as_id())?;
    if !is_local_login_dir(&current) {
        return None;
    }
    let portable = |account: &ProviderAccount| {
        !is_local_login_dir(account)
            && !account_login_mismatch(account, cli_tool)
            && super::ProviderService::managed_configuration_is_usable(provider, account)
    };
    let replacement = provider
        .default_account()
        .filter(|account| portable(account))
        .map(|account| account.id.clone())
        .or_else(|| {
            provider
                .resolve_account(
                    Some(crate::models::provider::DEFAULT_LOGIN_ACCOUNT_ID),
                    cli_tool.as_id(),
                )
                .map(|account| account.id.clone())
        })?;
    let runtime_label = match runtime {
        LaunchRuntime::Ssh => "SSH",
        _ => "WSL",
    };
    let note = format!(
        "Login account '{}' only exists on this machine; this {runtime_label} session uses account '{}' instead",
        current.id, replacement
    );
    plan.account_id = Some(replacement);
    Some(note)
}

pub fn validate_provider_runtime(
    plan: &ResolvedProviderPlan,
    runtime: LaunchRuntime,
    cli_tool: CliTool,
) -> AppResult<()> {
    if runtime == LaunchRuntime::Ssh && matches!(cli_tool, CliTool::Pi | CliTool::Omp) {
        let display = match cli_tool {
            CliTool::Omp => "Oh My Pi",
            _ => "Pi",
        };
        return Err(provider_error(
            "PI_SSH_UNSUPPORTED",
            format!(
                "{display} launch over SSH is disabled; use a local or WSL runtime so the native {display} installation and auth remain on the target host"
            ),
            cli_tool,
            plan.provider.as_ref().map(|provider| provider.id.as_str()),
        ));
    }
    // 登录账号的目录是本机路径：WSL / SSH 那一侧既看不到这个目录，也不该收到一个本机路径
    // 当 `CODEX_HOME` 之类的变量。明确拒绝，而不是把路径原样带过去。
    // （「配置目录」类型指向 ccswitch JSON 文件的旧用法不设目录变量，不受影响。）
    if runtime != LaunchRuntime::Local {
        if let Some(provider) = plan.provider.as_ref() {
            let account = provider.resolve_account(plan.account_id.as_deref(), cli_tool.as_id());
            let local_dir = account
                .as_ref()
                .and_then(|account| account.login_dir())
                .filter(|dir| !std::path::Path::new(dir).is_file());
            if local_dir.is_some() {
                let runtime_label = match runtime {
                    LaunchRuntime::Ssh => "SSH",
                    _ => "WSL",
                };
                let account_id = plan.account_id.clone().unwrap_or_default();
                return Err(AppError::coded_with_params(
                    "PROVIDER_LOGIN_ACCOUNT_LOCAL_ONLY",
                    format!(
                        "Login account '{account_id}' lives in a directory on this machine and cannot be used in a {runtime_label} session; choose the default login or a key account, or sign in on the {runtime_label} side"
                    ),
                    HashMap::from([
                        ("cliTool".to_string(), cli_tool.as_id().to_string()),
                        ("providerId".to_string(), provider.id.clone()),
                        ("accountId".to_string(), account_id),
                        ("runtime".to_string(), runtime_label.to_lowercase()),
                    ]),
                ));
            }
        }
    }
    // 托管供应商走 SSH 不再一刀切拒绝：应用内 SSH2 通道把凭证经带外文件送过去（不进任何
    // 进程参数）；只有系统 ssh 回退路径仍拒绝——那是传输层的事，判在 create_session。
    Ok(())
}

/// 登录账号属于别的 CLI：目录对不上，这次启动既没有密钥也没有登录。
fn account_login_mismatch(account: &ProviderAccount, cli_tool: CliTool) -> bool {
    account.kind == AccountKind::Login && account.cli_tool.as_deref() != Some(cli_tool.as_id())
}

/// 默认回退用：供应商的默认账号对这个 CLI 是否有可用的托管配置。
fn provider_has_managed_configuration(provider: &Provider, cli_tool: CliTool) -> bool {
    provider.default_account().is_some_and(|account| {
        !account_login_mismatch(account, cli_tool)
            && super::ProviderService::managed_configuration_is_usable(provider, account)
    })
}

fn compatible_default_provider_id<'a>(
    default_provider_id: Option<&'a str>,
    providers: &'a [Provider],
    cli_tool: CliTool,
    registry: &CliToolRegistry,
) -> Option<&'a str> {
    if default_provider_id == Some(crate::models::provider::SYSTEM_PROVIDER_ID) {
        return default_provider_id;
    }
    let adapter = registry.get(cli_tool.as_id())?;
    let selected = match default_provider_id {
        Some(id) => providers.iter().find(|provider| provider.id == id),
        None => providers.iter().find(|provider| provider.is_default),
    }?;
    if !provider_has_managed_configuration(selected, cli_tool) {
        return None;
    }
    let provider_type = serde_json::to_value(selected.provider_type)
        .ok()
        .and_then(|value| value.as_str().map(str::to_string))
        .unwrap_or_default();
    (adapter.capabilities().supports_provider
        && adapter
            .capabilities()
            .compatible_provider_types
            .iter()
            .any(|compatible| compatible == &provider_type))
    .then_some(selected.id.as_str())
}

fn normalize_id(id: Option<&str>) -> Option<&str> {
    id.map(str::trim).filter(|value| !value.is_empty())
}

fn native_plan(model_id: Option<&str>) -> ResolvedProviderPlan {
    ResolvedProviderPlan {
        mode: ProviderMode::Native,
        selection: LaunchProviderSelection::None,
        source: ProviderSource::Native,
        provider: None,
        account_id: None,
        model_id: model_id.map(str::to_string),
        model_label: None,
        model_default_effort: None,
        model_source: if model_id.is_some() {
            ModelSource::Request
        } else {
            ModelSource::NativeDefault
        },
    }
}

fn provider_model_error(
    code: &str,
    message: impl Into<String>,
    cli_tool: CliTool,
    provider_id: &str,
    model_id: &str,
) -> AppError {
    AppError::coded_with_params(
        code,
        message,
        HashMap::from([
            ("cliTool".to_string(), cli_tool.as_id().to_string()),
            ("providerId".to_string(), provider_id.to_string()),
            ("modelId".to_string(), model_id.to_string()),
        ]),
    )
}

fn provider_error(
    code: &str,
    message: impl Into<String>,
    cli_tool: CliTool,
    provider_id: Option<&str>,
) -> AppError {
    let mut params = HashMap::from([("cliTool".to_string(), cli_tool.as_id().to_string())]);
    if let Some(provider_id) = provider_id {
        params.insert("providerId".to_string(), provider_id.to_string());
    }
    AppError::coded_with_params(code, message, params)
}

#[cfg(test)]
#[path = "provider_resolver_tests.rs"]
mod tests;
