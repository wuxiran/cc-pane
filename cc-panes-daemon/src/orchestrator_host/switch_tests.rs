use super::*;
use cc_panes_core::models::orchestrator_settings::OrchestratorSettings;

fn auto() -> OrchestratorSettings {
    OrchestratorSettings {
        host: "auto".to_string(),
        ..OrchestratorSettings::default()
    }
}

#[test]
fn a_failed_reload_never_keeps_a_previous_auto() {
    use OrchestratorHostMode::{Auto, Desktop};
    assert_eq!(host_mode_after_reload(true, true, &auto(), None), Auto);
    assert_eq!(
        host_mode_after_reload(true, true, &auto(), Some("desktop")),
        Desktop
    );
    // 文件在但读不了 / 解析失败：内存里的 auto（上次读到的）不算数，环境变量也不救。
    assert_eq!(host_mode_after_reload(false, true, &auto(), None), Desktop);
    assert_eq!(
        host_mode_after_reload(false, true, &auto(), Some("auto")),
        Desktop
    );
    // 文件不存在：按默认设置（desktop），环境变量可以显式打开。
    assert_eq!(host_mode_after_reload(false, false, &auto(), None), Desktop);
    assert_eq!(
        host_mode_after_reload(false, false, &auto(), Some("auto")),
        Auto
    );
}

/// 真实 `SettingsService`：内存里是 `auto`，磁盘上的文件坏了 → 开关读成 `desktop`。
#[test]
fn a_corrupt_config_file_turns_hosting_off() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("config.toml");
    let settings = Arc::new(SettingsService::new_with_config_path(path.clone()));
    let mut current = settings.get_settings();
    current.orchestrator.host = "auto".to_string();
    settings
        .replace_settings_verbatim(current)
        .expect("save auto");
    std::fs::write(&path, "this is [not toml").expect("corrupt");
    assert_eq!(settings.get_settings().orchestrator.host, "auto");
    let mode = settings_host_mode(settings.clone());
    assert_eq!(mode(), OrchestratorHostMode::Desktop);
}
