use super::*;

fn temp_config_path(dir: &tempfile::TempDir) -> PathBuf {
    dir.path().join("config.toml")
}

#[test]
fn explicit_background_changes_merge_under_the_disk_lock() {
    let dir = tempfile::tempdir().unwrap();
    let path = temp_config_path(&dir);
    let a = SettingsService::new_with_config_path(path.clone());
    let b = SettingsService::new_with_config_path(path.clone());
    let calls = std::cell::RefCell::new(Vec::new());
    let register = |_: LoginItem, on| {
        calls.borrow_mut().push(on);
        Ok(())
    };
    let grant =
        serde_json::from_str(r#"{"host":"auto","loginStartup":true,"remoteApproval":true}"#)
            .unwrap();
    a.update_desktop_settings(a.get_settings(), grant, register)
        .unwrap();
    b.update_desktop_settings(b.get_settings(), Default::default(), register)
        .unwrap();
    assert!(b.get_settings().orchestrator.background.login_startup);
    let revoke = serde_json::from_str(r#"{"loginStartup":false,"remoteApproval":false}"#).unwrap();
    a.update_desktop_settings(a.get_settings(), revoke, register)
        .unwrap();
    let im_only = serde_json::from_str(r#"{"im":true}"#).unwrap();
    b.update_desktop_settings(b.get_settings(), im_only, register)
        .unwrap();
    let actual = b.get_settings().orchestrator;
    assert_eq!(actual.host, "auto");
    assert!(
        actual.background.im
            && !actual.background.remote_approval
            && !actual.background.login_startup
    );
    assert_eq!(*calls.borrow(), [true, false]);
    let enable = serde_json::from_str(r#"{"loginStartup":true}"#).unwrap();
    assert!(a
        .update_desktop_settings(a.get_settings(), enable, |_, _| anyhow::bail!(
            "registration failed"
        ))
        .is_err());
    assert!(
        !SettingsService::new_with_config_path(path)
            .get_settings()
            .orchestrator
            .background
            .login_startup
    );
}

#[test]
fn stale_snapshot_update_cannot_resurrect_a_revoked_grant() {
    let dir = tempfile::tempdir().unwrap();
    let path = temp_config_path(&dir);
    let desktop = SettingsService::new_with_config_path(path.clone());
    // The daemon's copy refreshes from disk only every ~2s.
    let daemon = SettingsService::new_with_config_path(path.clone());
    let keys = r#"{"remoteApproval":B,"preparedEngines":B,"acp":B,"loginStartup":B}"#;
    let grant = serde_json::from_str(&keys.replace('B', "true")).unwrap();
    desktop
        .update_desktop_settings(desktop.get_settings(), grant, |_, _| Ok(()))
        .unwrap();
    daemon.reload_from_disk().unwrap();
    let stale = daemon.get_settings();
    assert!(stale.orchestrator.background.remote_approval);
    let revoke = serde_json::from_str(&keys.replace('B', "false")).unwrap();
    desktop
        .update_desktop_settings(desktop.get_settings(), revoke, |_, _| Ok(()))
        .unwrap();
    // Within the refresh window the daemon saves an unrelated change.
    let mut next = stale;
    next.cli_launchers.overrides.insert(
        "pi".into(),
        crate::models::settings::CliLauncherOverride {
            command: "pi-test".into(),
        },
    );
    daemon.update_settings(next).unwrap();
    let disk = SettingsService::new_with_config_path(path).get_settings();
    let background = &disk.orchestrator.background;
    assert!(!background.remote_approval);
    assert!(!background.prepared_engines);
    assert!(!background.acp);
    assert!(!background.login_startup);
    assert_eq!(disk.cli_launchers.command_for("pi"), Some("pi-test"));
    assert!(!daemon.remote_approval_enabled());
}

#[test]
fn partial_writes_after_config_deletion_do_not_restore_grants() {
    let partial_writes: [fn(&SettingsService); 2] = [
        |s| s.update_main_window(|w| w.width = Some(900.0)).unwrap(),
        |s| {
            s.update_ccchan(|c| c.window_visible = !c.window_visible)
                .unwrap()
        },
    ];
    for write in partial_writes {
        let dir = tempfile::tempdir().unwrap();
        let path = temp_config_path(&dir);
        let service = SettingsService::new_with_config_path(path.clone());
        let mut granted = service.get_settings();
        granted.orchestrator.host = "auto".into();
        granted.orchestrator.background.remote_approval = true;
        granted.orchestrator.background.login_startup = true;
        granted.orchestrator.background.im = true;
        granted.terminal.daemon_enabled = !AppSettings::default().terminal.daemon_enabled;
        service.replace_settings_verbatim(granted).unwrap();
        std::fs::remove_file(&path).unwrap();
        write(&service);
        let defaults = AppSettings::default();
        for settings in [
            service.get_settings(),
            SettingsService::new_with_config_path(path.clone()).get_settings(),
        ] {
            assert_eq!(
                settings.orchestrator.background,
                defaults.orchestrator.background
            );
            assert_eq!(settings.orchestrator.host, defaults.orchestrator.host);
            assert_eq!(
                settings.terminal.daemon_enabled,
                defaults.terminal.daemon_enabled
            );
        }
    }
}

#[test]
fn web_cannot_grant_or_resurrect_background_access() {
    let dir = tempfile::tempdir().unwrap();
    let path = temp_config_path(&dir);
    let local = SettingsService::new_with_config_path(path.clone());
    let web = SettingsService::new_with_config_path(path.clone());
    let mut granted = local.get_settings();
    granted.orchestrator.host = "auto".into();
    granted.orchestrator.background.remote_approval = true;
    granted.orchestrator.background.login_startup = true;
    web.update_web_settings(granted.clone()).unwrap();
    assert_eq!(web.get_settings().orchestrator.host, "desktop");
    assert_eq!(
        web.get_settings().orchestrator.background,
        Default::default()
    );
    local.replace_settings_verbatim(granted.clone()).unwrap();
    assert!(web.remote_approval_enabled());
    web.update_web_settings(web.get_settings()).unwrap();
    assert!(web.get_settings().orchestrator.background.remote_approval);
    local
        .replace_settings_verbatim(AppSettings::default())
        .unwrap();
    assert!(!web.remote_approval_enabled());
    web.update_preserving_background(granted.clone()).unwrap();
    assert!(!web.remote_approval_enabled());
    web.update_web_settings(granted).unwrap();
    assert_eq!(
        web.get_settings().orchestrator.background,
        Default::default()
    );
    std::fs::write(&path, "invalid = [").unwrap();
    assert!(!web.remote_approval_enabled());
    assert!(web.update_web_settings(AppSettings::default()).is_err());
    assert_eq!(std::fs::read_to_string(path).unwrap(), "invalid = [");
}

#[test]
fn missing_config_file_falls_back_to_defaults() {
    let dir = tempfile::tempdir().unwrap();
    let service = SettingsService::new_with_config_path(temp_config_path(&dir));

    let settings = service.get_settings();
    let defaults = {
        let mut d = AppSettings::default();
        d.merge_missing_defaults();
        d
    };
    assert_eq!(settings.general.language, defaults.general.language);
    assert_eq!(settings.terminal.font_size, defaults.terminal.font_size);
    assert!(!settings.general.onboarding_completed);
    // 不应因读取失败而创建文件
    assert!(!temp_config_path(&dir).exists());
}

#[test]
fn legacy_config_promotes_auto_adopt_daemon_sessions_once() {
    let dir = tempfile::tempdir().unwrap();
    let path = temp_config_path(&dir);
    let mut legacy = AppSettings::default();
    legacy.terminal.auto_adopt_daemon_sessions = false;
    legacy.general.language = "en-US".to_string();
    let content = toml::to_string_pretty(&legacy)
        .unwrap()
        .lines()
        .filter(|line| !line.starts_with("settingsVersion = "))
        .collect::<Vec<_>>()
        .join("\n");
    std::fs::write(&path, content).unwrap();

    let service = SettingsService::new_with_config_path(path.clone());
    let migrated = service.get_settings();
    assert_eq!(migrated.general.language, "en-US");
    assert!(migrated.terminal.auto_adopt_daemon_sessions);

    let mut explicitly_disabled = migrated;
    explicitly_disabled.terminal.auto_adopt_daemon_sessions = false;
    service.update_settings(explicitly_disabled).unwrap();

    let reloaded = SettingsService::new_with_config_path(path).get_settings();
    assert!(!reloaded.terminal.auto_adopt_daemon_sessions);
}

#[test]
fn legacy_config_without_onboarding_field_does_not_interrupt_existing_users() {
    let dir = tempfile::tempdir().unwrap();
    let path = temp_config_path(&dir);
    std::fs::write(
        &path,
        r#"
[general]
autoStart = false
language = "en-US"
"#,
    )
    .unwrap();

    let service = SettingsService::new_with_config_path(path);
    let settings = service.get_settings();

    assert_eq!(settings.general.language, "en-US");
    assert!(settings.general.onboarding_completed);
}

#[test]
fn explicit_incomplete_onboarding_state_is_preserved() {
    let dir = tempfile::tempdir().unwrap();
    let path = temp_config_path(&dir);
    std::fs::write(
        &path,
        r#"
[general]
autoStart = false
language = "zh-CN"
onboardingCompleted = false
"#,
    )
    .unwrap();

    let service = SettingsService::new_with_config_path(path);
    assert!(!service.get_settings().general.onboarding_completed);
}

#[test]
fn corrupt_config_file_falls_back_to_defaults() {
    let dir = tempfile::tempdir().unwrap();
    let path = temp_config_path(&dir);
    std::fs::write(&path, "this is [ not valid toml").unwrap();

    let service = SettingsService::new_with_config_path(path);
    let settings = service.get_settings();
    assert_eq!(settings.general.language, "zh-CN");
    assert!(settings.general.onboarding_completed);
}

#[test]
fn loads_values_from_existing_config_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = temp_config_path(&dir);
    std::fs::write(
        &path,
        r#"
[general]
autoStart = false
language = "en-US"
"#,
    )
    .unwrap();

    let service = SettingsService::new_with_config_path(path);
    assert_eq!(service.get_settings().general.language, "en-US");
}

/// 老用户升级路径：磁盘上的 config.toml 还带着视频壁纸和背景音乐（已移到
/// live-wallpaper 插件）。光有 `#[serde(default)]` 不足以证明这条路能走通——
/// load_from_file 的解析失败会被静默吞掉，只看 wallpaper 字段有默认值会误判为通过。
/// 所以这里同时断言老配置里的其它值确实被读到了（= 真的解析成功，不是回落默认），
/// 并且之后任何一次保存都把旧的视频 / 音乐键原样写回，留给插件交接读取。
#[test]
fn legacy_config_toml_with_video_and_music_loads_and_keeps_them_on_save() {
    let dir = tempfile::tempdir().unwrap();
    let path = temp_config_path(&dir);
    std::fs::write(
        &path,
        r#"
[general]
autoStart = false
language = "en-US"

[wallpaper]
enabled = true
kind = "video"
file = "old-clip.mp4"
opacity = 0.8
blur = 12.0
dim = 0.6
terminalOpacity = 0.5

[wallpaper.video]
autoplay = true
playbackRate = 1.5
pauseWhenUnfocused = true
powerSaver = "never"

[wallpaper.music]
enabled = true
file = "old-bgm.mp3"
volume = 0.3
loopPlayback = true
autoplay = true
"#,
    )
    .unwrap();

    let service = SettingsService::new_with_config_path(path.clone());
    let settings = service.get_settings();

    // 真的解析成功（不是解析失败后回落默认）
    assert_eq!(settings.general.language, "en-US");
    assert!(settings.wallpaper.enabled);
    assert_eq!(settings.wallpaper.kind, "video");
    assert_eq!(settings.wallpaper.file.as_deref(), Some("old-clip.mp4"));
    assert_eq!(settings.wallpaper.opacity, 0.8);
    assert_eq!(settings.wallpaper.terminal_opacity, 0.5);
    // 老配置没有 glassBlur：落 0，壁纸之上不再叠面板玻璃模糊
    assert_eq!(settings.wallpaper.glass_blur, 0.0);

    // 前端提交的设置不带旧子表（界面已无入口）：保存后磁盘上仍在
    let mut incoming = settings.clone();
    incoming.wallpaper.legacy_video = None;
    incoming.wallpaper.legacy_music = None;
    service.update_settings(incoming).unwrap();
    service.update_main_window(|_| {}).unwrap();
    let raw: toml::Value = toml::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let wallpaper = &raw["wallpaper"];
    assert_eq!(wallpaper["kind"].as_str(), Some("video"));
    assert_eq!(wallpaper["video"]["powerSaver"].as_str(), Some("never"));
    assert_eq!(wallpaper["music"]["file"].as_str(), Some("old-bgm.mp3"));
    assert_eq!(wallpaper["music"]["volume"].as_float(), Some(0.3));
}

#[test]
fn load_applies_merge_missing_defaults() {
    let dir = tempfile::tempdir().unwrap();
    let path = temp_config_path(&dir);
    // font_size 越界，加载后应被归一化
    std::fs::write(
        &path,
        r#"
[terminal]
fontSize = 1
fontFamily = "monospace"
cursorStyle = "block"
cursorBlink = true
scrollback = 5000
"#,
    )
    .unwrap();

    let service = SettingsService::new_with_config_path(path);
    let settings = service.get_settings();
    assert_ne!(settings.terminal.font_size, 1);
    assert_eq!(settings.terminal.scrollback, 5_000);
}

#[test]
fn reload_from_disk_picks_up_external_changes() {
    let dir = tempfile::tempdir().unwrap();
    let path = temp_config_path(&dir);
    let service = SettingsService::new_with_config_path(path.clone());
    assert_eq!(service.get_settings().general.language, "zh-CN");

    // 模拟另一进程（app）写入新配置
    std::fs::write(
        &path,
        r#"
[general]
autoStart = false
language = "en-US"
"#,
    )
    .unwrap();

    service.reload_from_disk().expect("reload");
    assert_eq!(service.get_settings().general.language, "en-US");
}

#[test]
fn reload_from_disk_keeps_old_settings_on_error() {
    let dir = tempfile::tempdir().unwrap();
    let path = temp_config_path(&dir);
    std::fs::write(
        &path,
        "[general]\nautoStart = false\nlanguage = \"en-US\"\n",
    )
    .unwrap();
    let service = SettingsService::new_with_config_path(path.clone());
    assert_eq!(service.get_settings().general.language, "en-US");

    // 半写/损坏的文件：reload 必须失败且保留旧内存设置，不回落默认
    std::fs::write(&path, "this is [ not valid toml").unwrap();
    assert!(service.reload_from_disk().is_err());
    assert_eq!(service.get_settings().general.language, "en-US");
}

#[test]
fn update_settings_persists_to_file_and_memory() {
    let dir = tempfile::tempdir().unwrap();
    // 父目录不存在时应自动创建
    let path = dir.path().join("nested").join("config.toml");
    let service = SettingsService::new_with_config_path(path.clone());

    let mut settings = service.get_settings();
    settings.general.language = "en-US".to_string();
    settings.proxy.enabled = true;
    settings.proxy.host = "127.0.0.1".to_string();
    settings.proxy.port = 7890;
    settings.proxy.proxy_type = "http".to_string();
    service.update_settings(settings).unwrap();

    // 内存中已更新
    assert_eq!(service.get_settings().general.language, "en-US");
    assert!(service.get_settings().proxy.enabled);

    // 磁盘上可被新实例读回（round-trip）
    let reloaded = SettingsService::new_with_config_path(path);
    let settings = reloaded.get_settings();
    assert_eq!(settings.general.language, "en-US");
    assert_eq!(settings.proxy.host, "127.0.0.1");
    assert_eq!(settings.proxy.port, 7890);
}

#[test]
fn theme_shape_round_trips_through_persisted_settings() {
    let dir = tempfile::tempdir().unwrap();
    let path = temp_config_path(&dir);
    let service = SettingsService::new_with_config_path(path.clone());

    let mut settings = service.get_settings();
    settings.theme.shape = "glass".to_string();
    service.update_settings(settings).unwrap();

    let reloaded = SettingsService::new_with_config_path(path);
    assert_eq!(reloaded.get_settings().theme.shape, "glass");
}

#[test]
fn stale_full_settings_update_cannot_overwrite_new_window_geometry() {
    let dir = tempfile::tempdir().unwrap();
    let service = SettingsService::new_with_config_path(temp_config_path(&dir));
    let mut stale_frontend_settings = service.get_settings();

    service
        .update_main_window(|window| {
            window.width = Some(1280.0);
            window.maximized = Some(false);
        })
        .unwrap();
    stale_frontend_settings.general.language = "en-US".to_string();
    service.update_settings(stale_frontend_settings).unwrap();

    let saved = service.get_settings();
    assert_eq!(saved.general.language, "en-US");
    assert_eq!(saved.main_window.width, Some(1280.0));
    assert_eq!(saved.main_window.maximized, Some(false));
}

#[test]
fn window_geometry_update_preserves_current_business_settings() {
    let dir = tempfile::tempdir().unwrap();
    let service = SettingsService::new_with_config_path(temp_config_path(&dir));
    let mut settings = service.get_settings();
    settings.general.language = "en-US".to_string();
    settings.proxy.enabled = true;
    service.update_settings(settings).unwrap();

    service
        .update_main_window(|window| window.height = Some(720.0))
        .unwrap();

    let saved = service.get_settings();
    assert_eq!(saved.general.language, "en-US");
    assert!(saved.proxy.enabled);
    assert_eq!(saved.main_window.height, Some(720.0));
}

#[test]
fn failed_window_geometry_save_does_not_change_memory() {
    let dir = tempfile::tempdir().unwrap();
    let parent_file = dir.path().join("not-a-directory");
    std::fs::write(&parent_file, "occupied").unwrap();
    let service = SettingsService::new_with_config_path(parent_file.join("config.toml"));

    let result = service.update_main_window(|window| window.width = Some(999.0));

    assert!(result.is_err());
    assert_eq!(service.get_settings().main_window.width, None);
}

#[test]
fn get_proxy_env_vars_empty_when_disabled() {
    let dir = tempfile::tempdir().unwrap();
    let service = SettingsService::new_with_config_path(temp_config_path(&dir));
    assert!(service.get_proxy_env_vars().is_empty());
}

#[test]
fn get_proxy_env_vars_reflects_enabled_proxy() {
    let dir = tempfile::tempdir().unwrap();
    let service = SettingsService::new_with_config_path(temp_config_path(&dir));

    let mut settings = service.get_settings();
    settings.proxy.enabled = true;
    settings.proxy.proxy_type = "http".to_string();
    settings.proxy.host = "proxy.local".to_string();
    settings.proxy.port = 8080;
    service.update_settings(settings).unwrap();

    let vars = service.get_proxy_env_vars();
    assert_eq!(
        vars.get("HTTP_PROXY"),
        Some(&"http://proxy.local:8080".to_string())
    );
    assert_eq!(
        vars.get("ALL_PROXY"),
        Some(&"http://proxy.local:8080".to_string())
    );
}

#[test]
fn open_at_login_registers_on_desktop_saves_only() {
    let dir = tempfile::tempdir().unwrap();
    let service = SettingsService::new_with_config_path(temp_config_path(&dir));
    let calls = std::cell::RefCell::new(Vec::new());
    let register = |item: LoginItem, on: bool| {
        calls.borrow_mut().push((item, on));
        Ok(())
    };
    let with = |on: bool| {
        let mut settings = service.get_settings();
        settings.general.auto_start = on;
        settings
    };
    let save = |on: bool| {
        service
            .update_desktop_settings(with(on), Default::default(), register)
            .unwrap()
    };
    save(true);
    save(true);
    assert_eq!(*calls.borrow(), [(LoginItem::App, true)]);

    // Web and partial saves cannot flip it without registering.
    service.update_web_settings(with(false)).unwrap();
    assert!(service.get_settings().general.auto_start);

    save(false);
    assert_eq!(calls.borrow().last(), Some(&(LoginItem::App, false)));
    assert!(!service.get_settings().general.auto_start);

    // A refused registration leaves the switch off.
    let denied =
        service.update_desktop_settings(with(true), Default::default(), |_, _| anyhow::bail!("no"));
    assert!(denied.is_err());
    assert!(!service.get_settings().general.auto_start);
}
