//! `configOptions` normalization and keeping it in step with legacy `modes` / `models`.
use super::*;

/// Replace `configOptions` wholesale and mirror the `mode` / `model` categories into
/// the legacy `modes` / `models` fields so both surfaces agree on the current value.
/// 配置项的 id：ACP 规范字段是 `configId`，但 claude-agent-acp 实测发的是 `id`。
pub fn config_option_id(option: &Value) -> Option<&str> {
    option
        .get("configId")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
        .or_else(|| {
            option
                .get("id")
                .and_then(Value::as_str)
                .filter(|id| !id.is_empty())
        })
}

/// 只带 `id` 的条目补一个 `configId`（原 `id` 保留），下游（桌面 / 手机）统一读 `configId`。
pub fn normalize_config_options(mut options: Value) -> Value {
    if let Value::Array(items) = &mut options {
        for option in items.iter_mut() {
            let missing = option
                .get("configId")
                .and_then(Value::as_str)
                .is_none_or(str::is_empty);
            if !missing {
                continue;
            }
            if let Some(id) = config_option_id(option).map(str::to_string) {
                option["configId"] = Value::String(id);
            }
        }
    }
    options
}

pub(super) fn apply_config_options(snapshot: &mut AcpChatSnapshot, options: Value) {
    let options = normalize_config_options(options);
    if let Some(items) = options.as_array() {
        for option in items {
            let category = option.get("category").and_then(Value::as_str);
            let Some(current) = option.get("currentValue") else {
                continue;
            };
            match category {
                Some("mode") => {
                    if let Some(modes) = snapshot.modes.as_mut() {
                        modes["currentModeId"] = current.clone();
                    }
                }
                Some("model") => {
                    if let Some(models) = snapshot.models.as_mut() {
                        models["currentModelId"] = current.clone();
                    }
                }
                _ => {}
            }
        }
    }
    snapshot.config_options = Some(options);
}

/// Legacy `set_mode` / `set_model` / `current_mode_update` paths: keep the matching
/// `configOptions` entry's `currentValue` in step so the two surfaces never disagree.
pub(super) fn mirror_into_config_options(
    snapshot: &mut AcpChatSnapshot,
    category: &str,
    value: &Value,
) {
    if let Some(Value::Array(options)) = snapshot.config_options.as_mut() {
        for option in options.iter_mut() {
            if option.get("category").and_then(Value::as_str) == Some(category) {
                option["currentValue"] = value.clone();
            }
        }
    }
}

/// `config_option_update` carries the complete option list; the agent sends it when it
/// changes something itself (plan mode finished, model fallback, thinking level bumped
/// by a slash command, …).
pub(super) async fn sync_config_options_into_snapshot(
    session: &Arc<AcpChatSession>,
    params: &Value,
) {
    let Some(update) = params.get("update") else {
        return;
    };
    if update.get("sessionUpdate").and_then(Value::as_str) != Some("config_option_update") {
        return;
    }
    let Some(options) = update.get("configOptions").filter(|v| v.is_array()) else {
        return;
    };
    {
        let mut snapshot = session.snapshot.write().await;
        apply_config_options(&mut snapshot, options.clone());
    }
    session.emit_state().await;
}

pub(super) async fn sync_mode_update_into_snapshot(session: &Arc<AcpChatSession>, params: &Value) {
    let update = params.get("update");
    let is_mode_update = update
        .and_then(|u| u.get("sessionUpdate"))
        .and_then(Value::as_str)
        == Some("current_mode_update");
    if !is_mode_update {
        return;
    }
    let Some(mode_id) = update
        .and_then(|u| u.get("currentModeId"))
        .and_then(Value::as_str)
    else {
        return;
    };
    {
        let mut snapshot = session.snapshot.write().await;
        if let Some(modes) = snapshot.modes.as_mut() {
            modes["currentModeId"] = json!(mode_id);
        }
        mirror_into_config_options(&mut snapshot, "mode", &json!(mode_id));
    }
    session.emit_state().await;
}
