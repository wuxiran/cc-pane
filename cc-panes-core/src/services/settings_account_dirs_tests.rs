use super::*;
use crate::services::account_dirs::claude_settings;

/// 旧配置没有这一节也能加载；保存时整理空白与空项，再读回来不变。
#[test]
fn account_dirs_default_to_empty_and_round_trip() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    std::fs::write(&path, "settingsVersion = 1\n").unwrap();
    let service = SettingsService::new_with_config_path(path.clone());
    let mut next = service.get_settings();
    assert!(next.account_dirs.clis.is_empty());

    next.account_dirs = claude_settings(
        &[" ~/accounts/*/config ", "", "~/accounts/*/config"],
        Some(" ~/accounts/current "),
    );
    next.account_dirs
        .clis
        .insert("codex".into(), Default::default());
    service.update_settings(next).unwrap();
    let expected = claude_settings(&["~/accounts/*/config"], Some("~/accounts/current"));
    assert_eq!(service.get_settings().account_dirs, expected);
    let reloaded = SettingsService::new_with_config_path(path);
    assert_eq!(reloaded.get_settings().account_dirs, expected);
}

/// 新写入的不合法目录会被拒绝；手改文件留下的坏条目不妨碍保存别的设置。
#[test]
fn invalid_account_dirs_are_rejected_only_when_they_change() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    std::fs::write(&path, "[accountDirs.clis.claude]\ndirs = [\"~/**\"]\n").unwrap();
    let service = SettingsService::new_with_config_path(path);
    let mut next = service.get_settings();
    assert_eq!(next.account_dirs, claude_settings(&["~/**"], None));
    next.proxy.enabled = true;
    service.update_settings(next.clone()).unwrap();

    next.account_dirs = claude_settings(&["relative/dir"], None);
    assert!(service.update_settings(next.clone()).is_err());
    assert_eq!(
        service.get_settings().account_dirs,
        claude_settings(&["~/**"], None)
    );
    next.account_dirs = claude_settings(&["~/accounts/*/config"], None);
    service.update_settings(next).unwrap();
}
