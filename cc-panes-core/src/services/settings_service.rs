use crate::models::orchestrator_settings::BackgroundChanges;
use crate::models::settings::{AppSettings, MainWindowSettings};
use anyhow::{Context, Result};
use std::path::PathBuf;
use std::sync::Mutex;
use tracing::info;

/// 设置服务 - 管理应用配置
pub struct SettingsService {
    config_path: PathBuf,
    settings: Mutex<AppSettings>,
}

impl SettingsService {
    pub fn new() -> Self {
        let config_path = crate::utils::app_config_dir().join("config.toml");

        Self::new_with_config_path(config_path)
    }

    pub fn new_with_config_path(config_path: PathBuf) -> Self {
        let existing_config = config_path.is_file();
        let mut settings = Self::load_from_file(&config_path).unwrap_or_else(|_| {
            let mut defaults = AppSettings::default();
            // A missing file means a fresh data directory. An unreadable existing file
            // belongs to an established user and must never reopen onboarding.
            defaults.general.onboarding_completed = existing_config;
            defaults
        });
        settings.merge_missing_defaults();

        info!(config_path = %config_path.display(), "Settings loaded");

        Self {
            config_path,
            settings: Mutex::new(settings),
        }
    }

    /// 从文件加载配置
    fn load_from_file(path: &PathBuf) -> Result<AppSettings> {
        let content = std::fs::read_to_string(path).with_context(|| "Failed to read config")?;
        let settings: AppSettings =
            toml::from_str(&content).with_context(|| "Failed to parse config.toml")?;
        Ok(settings)
    }

    /// 保存配置到文件（同目录临时文件 + rename 原子替换，
    /// 避免 daemon 等其他进程 reload 时读到半写文件）
    fn save_to_file(&self, settings: &AppSettings) -> Result<()> {
        // 确保目录存在
        if let Some(parent) = self.config_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let content =
            toml::to_string_pretty(settings).with_context(|| "Failed to serialize settings")?;
        crate::utils::atomic_file::write_atomic(&self.config_path, content)
            .with_context(|| "Failed to replace config")?;
        Ok(())
    }

    /// 从磁盘重读配置（供 daemon 等长驻进程感知其他进程写入的变更）。
    /// 读取/解析失败时保留内存中的旧设置并返回 Err——调用方据此跳过依赖
    /// 新配置的动作，绝不能回落到默认值。
    pub fn reload_from_disk(&self) -> Result<()> {
        let mut settings = Self::load_from_file(&self.config_path)?;
        settings.merge_missing_defaults();
        let mut current = self.settings.lock().unwrap_or_else(|e| e.into_inner());
        *current = settings;
        Ok(())
    }

    /// 配置文件路径（daemon 传参/存在性检查用）
    pub fn config_path(&self) -> &std::path::Path {
        &self.config_path
    }

    /// 获取当前设置
    pub fn get_settings(&self) -> AppSettings {
        self.settings
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    // Keep the lock on a stable sibling. Replacing config.toml atomically
    // changes its inode and would otherwise invalidate a read/modify/write lock.
    fn write_lock(&self) -> Result<std::fs::File> {
        if let Some(parent) = self.config_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.config_path.with_extension("toml.write-lock"))?;
        file.lock()?;
        Ok(file)
    }

    /// Generic whole-settings write. Callers usually hold a snapshot that may
    /// be seconds old (e.g. the daemon refreshes every ~2s), so it must never
    /// be authority over the background grants, host mode or daemon switch:
    /// those are re-read from disk under the write lock. Only the desktop's
    /// explicit grant-editing path (`update_desktop_settings`) changes them.
    pub fn update_settings(&self, settings: AppSettings) -> Result<()> {
        self.save_update(settings, Some(BackgroundChanges::default()), |_| Ok(()))
    }

    /// Write every field verbatim, including background grants and host mode,
    /// without consulting the disk. Seeding only (fixtures, tests, first-run
    /// setup); never call it with a snapshot that another writer may have
    /// superseded.
    pub fn replace_settings_verbatim(&self, settings: AppSettings) -> Result<()> {
        self.save_update(settings, None, |_| Ok(()))
    }

    /// Only a local desktop can configure unattended capabilities. Never use
    /// a stale in-memory snapshot to restore a grant revoked by another writer.
    pub fn update_web_settings(&self, settings: AppSettings) -> Result<()> {
        self.save_update(settings, Some(BackgroundChanges::default()), |_| Ok(()))
    }

    /// Partial desktop updates (tray, window, Web password) are never
    /// authority to change the background capabilities.
    pub fn update_preserving_background(&self, settings: AppSettings) -> Result<()> {
        self.save_update(settings, Some(BackgroundChanges::default()), |_| Ok(()))
    }

    /// Check the current on-disk grant at the point of use, without replacing
    /// any in-memory settings. Missing or malformed files are not grants.
    pub fn remote_approval_enabled(&self) -> bool {
        Self::load_from_file(&self.config_path)
            .is_ok_and(|s| s.orchestrator.background.remote_approval)
    }

    pub fn update_desktop_settings(
        &self,
        settings: AppSettings,
        changes: BackgroundChanges,
        register: impl Fn(bool) -> Result<()>,
    ) -> Result<()> {
        self.save_update(settings, Some(changes), register)
    }

    fn save_update(
        &self,
        mut next: AppSettings,
        changes: Option<BackgroundChanges>,
        register: impl Fn(bool) -> Result<()>,
    ) -> Result<()> {
        let mut current = self.settings.lock().unwrap_or_else(|e| e.into_inner());
        let _lock = self.write_lock()?;
        let mut registration = None;
        if let Some(changes) = changes {
            let disk = if self.config_path.try_exists()? {
                Self::load_from_file(&self.config_path)?
            } else {
                AppSettings::default()
            };
            next.orchestrator.background = disk.orchestrator.background;
            next.orchestrator.host = disk.orchestrator.host;
            next.terminal.daemon_enabled = disk.terminal.daemon_enabled;
            let old = next.orchestrator.background.login_startup;
            changes.apply(&mut next)?;
            let new = next.orchestrator.background.login_startup;
            if old != new {
                registration = Some((old, new));
            }
        }
        next.main_window = current.main_window.clone();
        next.wallpaper.keep_legacy_from(&current.wallpaper);
        next.merge_missing_defaults();
        // Only check an actual change: a hand-edited bad entry must not block other settings.
        if next.account_dirs != current.account_dirs {
            if let Some(home) = dirs::home_dir() {
                crate::services::account_dirs::validate(&next.account_dirs, &home)
                    .map_err(anyhow::Error::msg)?;
            }
        }
        // Hold the same cross-process lock across the OS change, atomic
        // config replacement and possible rollback. Never register on reload.
        if let Some((_, new)) = registration {
            register(new)?;
        }
        if let Err(error) = self.save_to_file(&next) {
            if let Some((old, _)) = registration {
                register(old)
                    .with_context(|| format!("Failed to roll back login item after {error}"))?;
            }
            return Err(error);
        }
        info!("Settings updated and saved");
        *current = next;
        Ok(())
    }

    fn latest_for_partial_write(&self, current: &AppSettings) -> Result<AppSettings> {
        if self.config_path.try_exists()? {
            let mut next = Self::load_from_file(&self.config_path)?;
            next.merge_missing_defaults();
            Ok(next)
        } else {
            // A missing file grants nothing: keep the cached business
            // settings but never restore protected fields from memory.
            let mut next = current.clone();
            let defaults = AppSettings::default();
            next.orchestrator.background = defaults.orchestrator.background;
            next.orchestrator.host = defaults.orchestrator.host;
            next.terminal.daemon_enabled = defaults.terminal.daemon_enabled;
            Ok(next)
        }
    }

    /// 原子更新主窗口几何，避免与前端整份设置保存互相覆盖。
    pub fn update_main_window(&self, update: impl FnOnce(&mut MainWindowSettings)) -> Result<()> {
        let mut current = self.settings.lock().unwrap_or_else(|e| e.into_inner());
        let _lock = self.write_lock()?;
        let mut next = self.latest_for_partial_write(&current)?;
        update(&mut next.main_window);
        self.save_to_file(&next)?;
        *current = next;
        Ok(())
    }

    /// Update only companion settings under the same lock as the save.
    pub fn update_ccchan(
        &self,
        update: impl FnOnce(&mut crate::models::settings::CCChanSettings),
    ) -> Result<()> {
        let mut current = self.settings.lock().unwrap_or_else(|e| e.into_inner());
        let _lock = self.write_lock()?;
        let mut next = self.latest_for_partial_write(&current)?;
        update(&mut next.ccchan);
        next.ccchan.merge_missing_defaults();
        self.save_to_file(&next)?;
        *current = next;
        Ok(())
    }

    /// 获取代理环境变量
    pub fn get_proxy_env_vars(&self) -> std::collections::HashMap<String, String> {
        self.settings
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .proxy
            .to_env_vars()
    }
}

impl Default for SettingsService {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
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
        let register = |on| {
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
        let revoke =
            serde_json::from_str(r#"{"loginStartup":false,"remoteApproval":false}"#).unwrap();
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
            .update_desktop_settings(a.get_settings(), enable, |_| anyhow::bail!(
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
            .update_desktop_settings(desktop.get_settings(), grant, |_| Ok(()))
            .unwrap();
        daemon.reload_from_disk().unwrap();
        let stale = daemon.get_settings();
        assert!(stale.orchestrator.background.remote_approval);
        let revoke = serde_json::from_str(&keys.replace('B', "false")).unwrap();
        desktop
            .update_desktop_settings(desktop.get_settings(), revoke, |_| Ok(()))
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

    /// 旧配置没有这一节也能加载；保存时整理空白与空项，再读回来不变。
    #[test]
    fn account_dirs_default_to_empty_and_round_trip() {
        use crate::services::account_dirs::claude_settings;
        let dir = tempfile::tempdir().unwrap();
        let path = temp_config_path(&dir);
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
        use crate::services::account_dirs::claude_settings;
        let dir = tempfile::tempdir().unwrap();
        let path = temp_config_path(&dir);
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
}
