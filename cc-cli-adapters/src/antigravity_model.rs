//! Antigravity（`agy`）本次会话的模型与推理强度：`--model <id>` / `--effort <档位>`。
//!
//! 两个 flag 都只作用于当前会话（`agy --help`："Model for the current CLI session" /
//! "Reasoning effort for the current CLI session"），2027-01 用 agy 1.5.22 实测不改
//! `<gemini 目录>/antigravity-cli/settings.json` 的 `model`。
//!
//! `agy models` 的模型 id 多数自带档位后缀（`gemini-4-carbon-medium`），也接受去掉后缀的
//! 族名（`gemini-4-carbon`）。agy 1.5.22 `-p` 实测的校验：
//! - `--model gemini-4-carbon --effort xhigh` → `has no "xhigh" effort (available: low, medium, high)`；
//! - `--model gemini-4-carbon-medium --effort high` → `conflicts with --effort=high`；
//!   同档位（`--effort medium`）可以；
//! - `--model gemini-pro-orchestrator --effort high` → `--effort is not supported`；
//! - 认不出的模型 → `is not recognized as a known model`。
//!
//! `-p` 下这些都直接退出，交互模式只在 TUI 里警告并忽略——CC-Panes 的终端会话是交互模式，
//! 所以这里先按模型目录校验，做不到的（降档、冲突、模型没有档位、认不出）都变成
//! [`LaunchOptionWarning`]，由适配器推成启动提示，回到派发方手里，不静默换成别的模型 / 档位。

use crate::launch_args::{LaunchArgsInput, LaunchRuntime, SelectedModel};

/// 从低到高的全部档位（`agy --help` 的枚举顺序）。
pub(crate) const EFFORT_LEVELS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];

/// 一个模型支持的推理强度。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EffortSupport {
    /// low..=上限（[`EFFORT_LEVELS`] 下标）。
    UpTo(usize),
    /// 模型没有档位（Orchestrator），传了 agy 会拒绝。
    None,
    /// 认不出的模型。
    Unknown,
}

/// 按 `agy models`（1.5.22，2027-01）的目录：Neon / Hydrogen / Helium 有 low..xhigh，
/// Carbon、Claude Opus / Sonnet 有 low..high，Orchestrator 没有档位。
/// `model` 为 None = 没选过模型，agy 用默认模型 Carbon。模型 id 与显示名都认。
pub(crate) fn effort_support(model: Option<&str>) -> EffortSupport {
    let Some(model) = model else {
        return EffortSupport::UpTo(2);
    };
    let model = model.to_ascii_lowercase();
    if model.contains("orchestrator") {
        EffortSupport::None
    } else if ["neon", "hydrogen", "helium"]
        .iter()
        .any(|family| model.contains(family))
    {
        EffortSupport::UpTo(3)
    } else if model.contains("carbon")
        || (model.contains("claude") && (model.contains("opus") || model.contains("sonnet")))
    {
        EffortSupport::UpTo(2)
    } else {
        EffortSupport::Unknown
    }
}

pub(crate) fn effort_level_index(requested: &str) -> Option<usize> {
    EFFORT_LEVELS
        .iter()
        .position(|level| level.eq_ignore_ascii_case(requested.trim()))
}

/// 模型 id 自带的档位后缀（`gemini-4-carbon-medium` → medium）；显示名不算。
pub(crate) fn pinned_effort(model: &str) -> Option<usize> {
    let model = model.trim();
    if model.contains(char::is_whitespace) {
        return None;
    }
    let (_, suffix) = model.rsplit_once('-')?;
    effort_level_index(suffix)
}

/// 请求档位收敛到模型支持的最高档：`xhigh` / `max` 在只有 low..high 的模型上落成 `high`；
/// 模型没有档位（Orchestrator）、认不出或请求无效时返回 None（不传 `--effort`）。
/// `model` 为 None = 没选过模型（agy 默认 Carbon）。
pub fn antigravity_effort_for_model(requested: &str, model: Option<&str>) -> Option<&'static str> {
    let requested = effort_level_index(requested)?;
    match effort_support(model) {
        EffortSupport::UpTo(ceiling) => Some(EFFORT_LEVELS[requested.min(ceiling)]),
        EffortSupport::None | EffortSupport::Unknown => None,
    }
}

/// extraArgs 里给的模型（`--model X` / `--model=X` / `-m X` / `-m=X`，后出现的胜出）：
/// agy 以命令行为准，收敛档位要按它算。
pub(crate) fn model_from_extra_args(args: &[String]) -> Option<String> {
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

/// 请求了、但没有原样生效的模型 / 推理强度。`reason` 是机器可读的原因代码。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchOptionWarning {
    pub reason: &'static str,
    pub message: String,
}

impl LaunchOptionWarning {
    fn new(reason: &'static str, message: String) -> Self {
        Self { reason, message }
    }
}

/// 本次启动实际传给 agy 的模型 / 推理强度，以及没有原样生效的部分。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AntigravityModelSelection {
    /// 要加的 `--model`（None = 没请求，或 extraArgs 里已经有）。
    pub model: Option<String>,
    /// 要加的 `--effort`。
    pub effort: Option<&'static str>,
    /// 请求的推理强度原样生效（没有警告；含模型 id 的档位后缀正好等于请求、不必再传的情况）。
    pub effort_applied: bool,
    pub warnings: Vec<LaunchOptionWarning>,
}

/// 纯函数：只看启动输入（`selected_model` 由调用方读好），本机 / WSL / SSH 共用。
pub fn antigravity_model_selection(
    input: &LaunchArgsInput<'_>,
    extra_args: &[String],
) -> AntigravityModelSelection {
    let mut selection = AntigravityModelSelection::default();
    let requested_model = input.model_id();
    let extra_model = model_from_extra_args(extra_args);
    match (requested_model, extra_model.as_deref()) {
        (Some(requested), Some(extra)) if requested != extra.trim() => {
            selection.warnings.push(LaunchOptionWarning::new(
                "modelOverriddenByExtraArgs",
                format!("请求的模型 {requested} 没有生效：extraArgs 里的 --model {extra} 优先"),
            ));
        }
        (Some(requested), None) => selection.model = Some(requested.to_string()),
        _ => {}
    }
    let Some(requested) = crate::effort_from_options(input.adapter_options) else {
        return selection;
    };
    if input.runtime != LaunchRuntime::Local {
        selection.warnings.push(LaunchOptionWarning::new(
            "effortLocalOnly",
            format!("推理强度 {requested} 没有生效：Antigravity 的 --effort 只在本机启动时传"),
        ));
        return selection;
    }
    let explicit_model = extra_model.as_deref().or(requested_model);
    let (effort, warning) = match explicit_model {
        Some(model) => effort_for_explicit_model(&requested, model),
        None => effort_for_selected_model(&requested, &input.selected_model),
    };
    selection.effort = effort;
    selection.effort_applied = warning.is_none();
    selection.warnings.extend(warning);
    selection
}

/// 显式指定了模型（modelId / extraArgs）：按它校验，不看 agy 里选中的模型。
fn effort_for_explicit_model(
    requested: &str,
    model: &str,
) -> (Option<&'static str>, Option<LaunchOptionWarning>) {
    let Some(index) = effort_level_index(requested) else {
        return (None, None);
    };
    if let Some(pinned) = pinned_effort(model) {
        if pinned == index {
            // 模型 id 已经是这个档位：不用再传（传了也等价）
            return (None, None);
        }
        let pinned = EFFORT_LEVELS[pinned];
        return (
            None,
            Some(LaunchOptionWarning::new(
                "effortConflictsWithModel",
                format!(
                    "推理强度 {requested} 没有生效：模型 {model} 自带档位 {pinned}，按 {pinned} 运行；\
                     要另选档位请用不带档位后缀的模型 id"
                ),
            )),
        );
    }
    clamp_to_model(requested, index, Some(model), model)
}

/// 没指定模型：`--effort` 作用于用户在 agy 里选中的模型（CHANGELOG），按它收敛。
fn effort_for_selected_model(
    requested: &str,
    selected: &SelectedModel,
) -> (Option<&'static str>, Option<LaunchOptionWarning>) {
    let Some(index) = effort_level_index(requested) else {
        return (None, None);
    };
    match selected {
        SelectedModel::Named(model) => {
            if effort_support(Some(model)) == EffortSupport::Unknown {
                return (
                    None,
                    Some(LaunchOptionWarning::new(
                        "effortModelUnknown",
                        format!(
                            "推理强度 {requested} 没有生效：认不出 agy 里选中的模型 {model} 支持哪些档位，\
                             这次没传 --effort；同时指定模型即可"
                        ),
                    )),
                );
            }
            clamp_to_model(requested, index, Some(model), model)
        }
        SelectedModel::CliDefault => clamp_to_model(requested, index, None, "默认模型 Carbon"),
        SelectedModel::Unknown => (
            None,
            Some(LaunchOptionWarning::new(
                "effortModelUnknown",
                format!(
                    "推理强度 {requested} 没有生效：读不到 agy 里选中的模型，这次没传 --effort；\
                     同时指定模型即可"
                ),
            )),
        ),
    }
}

fn clamp_to_model(
    requested: &str,
    index: usize,
    model: Option<&str>,
    label: &str,
) -> (Option<&'static str>, Option<LaunchOptionWarning>) {
    match effort_support(model) {
        EffortSupport::UpTo(ceiling) if index <= ceiling => (Some(EFFORT_LEVELS[index]), None),
        EffortSupport::UpTo(ceiling) => {
            let level = EFFORT_LEVELS[ceiling];
            (
                Some(level),
                Some(LaunchOptionWarning::new(
                    "effortDowngraded",
                    format!("推理强度 {requested} 超出模型 {label} 支持的范围（最高 {level}），已降为 {level}"),
                )),
            )
        }
        EffortSupport::None => (
            None,
            Some(LaunchOptionWarning::new(
                "effortUnsupportedByModel",
                format!("推理强度 {requested} 没有生效：模型 {label} 没有推理强度档位，这次没传 --effort"),
            )),
        ),
        // 显式指定、但目录里没有的模型：按请求原样传，由 agy 校验（交互模式下不支持时它只警告并忽略）
        EffortSupport::Unknown => (
            Some(EFFORT_LEVELS[index]),
            Some(LaunchOptionWarning::new(
                "effortUnverified",
                format!(
                    "推理强度 {requested} 按请求原样传给了 agy，但 CC-Panes 认不出模型 {label} 支持哪些档位；\
                     agy 不支持时会忽略它"
                ),
            )),
        ),
    }
}

#[cfg(test)]
#[path = "antigravity_model_tests.rs"]
mod tests;
