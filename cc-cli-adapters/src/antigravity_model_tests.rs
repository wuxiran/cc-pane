use super::*;
use serde_json::{json, Value};
use std::collections::HashMap;

fn options(
    model: Option<&str>,
    effort: Option<&str>,
    extra: Option<Value>,
) -> HashMap<String, Value> {
    let mut options = HashMap::new();
    if let Some(model) = model {
        options.insert(crate::MODEL_ID_OPTION.to_string(), json!(model));
    }
    if let Some(effort) = effort {
        options.insert("effort".to_string(), json!(effort));
    }
    if let Some(extra) = extra {
        options.insert("extraArgs".to_string(), extra);
    }
    options
}

fn select(options: &HashMap<String, Value>, selected: SelectedModel) -> AntigravityModelSelection {
    select_on(LaunchRuntime::Local, options, selected)
}

fn select_on(
    runtime: LaunchRuntime,
    options: &HashMap<String, Value>,
    selected: SelectedModel,
) -> AntigravityModelSelection {
    let input = LaunchArgsInput {
        selected_model: selected,
        ..LaunchArgsInput::new(runtime, "/srv/app", options)
    };
    let extra = crate::extra_args_from_options(options);
    antigravity_model_selection(&input, &extra)
}

fn reasons(selection: &AntigravityModelSelection) -> Vec<&'static str> {
    selection
        .warnings
        .iter()
        .map(|warning| warning.reason)
        .collect()
}

#[test]
fn requested_model_is_passed_for_this_session_on_every_runtime() {
    let options = options(Some("gemini-4-neon-high"), None, None);
    for runtime in [LaunchRuntime::Local, LaunchRuntime::Wsl, LaunchRuntime::Ssh] {
        let selection = select_on(runtime, &options, SelectedModel::Unknown);
        assert_eq!(
            selection.model.as_deref(),
            Some("gemini-4-neon-high"),
            "{runtime:?}"
        );
        assert!(selection.warnings.is_empty(), "{runtime:?}");
    }
}

#[test]
fn effort_is_checked_against_the_requested_model_not_the_selected_one() {
    // agy 里选的是 Carbon（最高 high），请求的是 Neon 族：xhigh 原样生效
    let options = options(Some("gemini-4-neon"), Some("xhigh"), None);
    let selection = select(
        &options,
        SelectedModel::Named("Gemini 4 Carbon (Medium)".into()),
    );
    assert_eq!(selection.model.as_deref(), Some("gemini-4-neon"));
    assert_eq!(selection.effort, Some("xhigh"));
    assert!(selection.effort_applied);
    assert!(selection.warnings.is_empty());
}

#[test]
fn effort_above_the_requested_models_ceiling_is_downgraded_with_a_warning() {
    let options = options(Some("gemini-4-carbon"), Some("max"), None);
    let selection = select(&options, SelectedModel::Unknown);
    assert_eq!(selection.effort, Some("high"));
    assert_eq!(reasons(&selection), vec!["effortDowngraded"]);
    let message = &selection.warnings[0].message;
    assert!(
        message.contains("max") && message.contains("high"),
        "{message}"
    );
}

#[test]
fn model_id_with_a_different_effort_suffix_reports_the_conflict() {
    // agy 1.5.22：`--model gemini-4-carbon-medium --effort high` → conflicts
    let options = options(Some("gemini-4-carbon-medium"), Some("high"), None);
    let selection = select(&options, SelectedModel::Unknown);
    assert_eq!(selection.model.as_deref(), Some("gemini-4-carbon-medium"));
    assert_eq!(selection.effort, None);
    assert!(!selection.effort_applied);
    assert_eq!(reasons(&selection), vec!["effortConflictsWithModel"]);
    assert!(selection.warnings[0].message.contains("medium"));
}

#[test]
fn model_id_with_the_same_effort_suffix_needs_no_effort_flag() {
    let options = options(Some("gemini-4-carbon-medium"), Some("medium"), None);
    let selection = select(&options, SelectedModel::Unknown);
    assert_eq!(selection.effort, None);
    assert!(selection.effort_applied);
    assert!(selection.warnings.is_empty());
}

#[test]
fn model_without_effort_levels_reports_the_dropped_effort() {
    let options = options(Some("gemini-pro-orchestrator"), Some("high"), None);
    let selection = select(&options, SelectedModel::Unknown);
    assert_eq!(selection.model.as_deref(), Some("gemini-pro-orchestrator"));
    assert_eq!(selection.effort, None);
    assert_eq!(reasons(&selection), vec!["effortUnsupportedByModel"]);
}

#[test]
fn unknown_requested_model_passes_effort_through_and_says_it_is_unverified() {
    let options = options(Some("gemini-9-quasar"), Some("low"), None);
    let selection = select(&options, SelectedModel::Unknown);
    assert_eq!(selection.model.as_deref(), Some("gemini-9-quasar"));
    assert_eq!(selection.effort, Some("low"));
    assert_eq!(reasons(&selection), vec!["effortUnverified"]);
}

#[test]
fn extra_args_model_wins_and_the_dropped_request_model_is_reported() {
    let overridden = options(
        Some("gemini-4-carbon"),
        Some("xhigh"),
        Some(json!(["--model", "gemini-4-neon"])),
    );
    let selection = select(&overridden, SelectedModel::Unknown);
    assert_eq!(selection.model, None, "extraArgs already carry --model");
    assert_eq!(
        selection.effort,
        Some("xhigh"),
        "clamped against the extraArgs model"
    );
    assert_eq!(reasons(&selection), vec!["modelOverriddenByExtraArgs"]);

    let same = options(
        Some("gemini-4-neon"),
        None,
        Some(json!(["--model=gemini-4-neon"])),
    );
    let selection = select(&same, SelectedModel::Unknown);
    assert_eq!(selection.model, None);
    assert!(selection.warnings.is_empty());
}

#[test]
fn without_a_model_effort_clamps_to_the_selected_model_and_reports_it() {
    let effort = options(None, Some("max"), None);
    let selection = select(&effort, SelectedModel::Named("Gemini 4 Neon (High)".into()));
    assert_eq!(selection.model, None);
    assert_eq!(selection.effort, Some("xhigh"));
    assert_eq!(reasons(&selection), vec!["effortDowngraded"]);

    let selection = select(&effort, SelectedModel::CliDefault);
    assert_eq!(selection.effort, Some("high"));
    assert_eq!(reasons(&selection), vec!["effortDowngraded"]);

    let high = options(None, Some("high"), None);
    let selection = select(&high, SelectedModel::CliDefault);
    assert_eq!(selection.effort, Some("high"));
    assert!(selection.warnings.is_empty());

    for selected in [
        SelectedModel::Unknown,
        SelectedModel::Named("Gemini 9 Quasar (Preview)".into()),
    ] {
        let selection = select(&high, selected.clone());
        assert_eq!(selection.effort, None, "{selected:?}");
        assert!(!selection.effort_applied, "{selected:?}");
        assert_eq!(
            reasons(&selection),
            vec!["effortModelUnknown"],
            "{selected:?}"
        );
    }
}

#[test]
fn effort_outside_local_launches_is_reported() {
    let options = options(Some("gemini-4-neon"), Some("high"), None);
    let selection = select_on(LaunchRuntime::Wsl, &options, SelectedModel::Unknown);
    assert_eq!(selection.model.as_deref(), Some("gemini-4-neon"));
    assert_eq!(selection.effort, None);
    assert_eq!(reasons(&selection), vec!["effortLocalOnly"]);
}

#[test]
fn nothing_requested_means_no_flags_and_no_warnings() {
    let selection = select(&options(None, None, None), SelectedModel::CliDefault);
    assert_eq!(selection, AntigravityModelSelection::default());
}

#[test]
fn effort_support_follows_the_agy_model_catalog() {
    for (model, expected) in [
        ("gemini-4-neon-high", EffortSupport::UpTo(3)),
        ("gemini-4-hydrogen", EffortSupport::UpTo(3)),
        ("gemini-helium-low", EffortSupport::UpTo(3)),
        ("Gemini 4 Carbon (Medium)", EffortSupport::UpTo(2)),
        ("claude-opus-5-5-high", EffortSupport::UpTo(2)),
        ("claude-sonnet-5-5", EffortSupport::UpTo(2)),
        ("gemini-pro-orchestrator-neon", EffortSupport::None),
        ("Orchestrator (Carbon)", EffortSupport::None),
        ("gemini-9-quasar", EffortSupport::Unknown),
    ] {
        assert_eq!(effort_support(Some(model)), expected, "{model}");
    }
    assert_eq!(effort_support(None), EffortSupport::UpTo(2));
}

#[test]
fn pinned_effort_only_reads_model_id_suffixes() {
    assert_eq!(pinned_effort("gemini-4-carbon-medium"), Some(1));
    assert_eq!(pinned_effort("gemini-4-neon-xhigh"), Some(3));
    assert_eq!(pinned_effort("gemini-4-carbon"), None);
    assert_eq!(pinned_effort("gemini-pro-orchestrator"), None);
    assert_eq!(pinned_effort("Gemini 4 Carbon (Medium)"), None);
}
