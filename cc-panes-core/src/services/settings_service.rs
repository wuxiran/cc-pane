use crate::models::orchestrator_settings::BackgroundChanges;
use crate::models::settings::{AppSettings, MainWindowSettings};
use anyhow::{Context, Result};
use std::path::PathBuf;
use std::sync::Mutex;
use tracing::info;

/// What a saved setting registers with the OS to run when the user logs in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoginItem {
    /// Open the desktop app (`general.auto_start`).
    App,
    /// Bootstrap the background daemon only (`background.login_startup`).
    Background,
}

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
        self.save_update(
            settings,
            Some(BackgroundChanges::default()),
            false,
            |_, _| Ok(()),
        )
    }

    /// Write every field verbatim, including background grants and host mode,
    /// without consulting the disk. Seeding only (fixtures, tests, first-run
    /// setup); never call it with a snapshot that another writer may have
    /// superseded.
    pub fn replace_settings_verbatim(&self, settings: AppSettings) -> Result<()> {
        self.save_update(settings, None, false, |_, _| Ok(()))
    }

    /// Only a local desktop can configure unattended capabilities. Never use
    /// a stale in-memory snapshot to restore a grant revoked by another writer.
    pub fn update_web_settings(&self, settings: AppSettings) -> Result<()> {
        self.save_update(
            settings,
            Some(BackgroundChanges::default()),
            false,
            |_, _| Ok(()),
        )
    }

    /// Partial desktop updates (tray, window, Web password) are never
    /// authority to change the background capabilities.
    pub fn update_preserving_background(&self, settings: AppSettings) -> Result<()> {
        self.save_update(
            settings,
            Some(BackgroundChanges::default()),
            false,
            |_, _| Ok(()),
        )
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
        register: impl Fn(LoginItem, bool) -> Result<()>,
    ) -> Result<()> {
        self.save_update(settings, Some(changes), true, register)
    }

    fn save_update(
        &self,
        mut next: AppSettings,
        changes: Option<BackgroundChanges>,
        desktop: bool,
        register: impl Fn(LoginItem, bool) -> Result<()>,
    ) -> Result<()> {
        let mut current = self.settings.lock().unwrap_or_else(|e| e.into_inner());
        let _lock = self.write_lock()?;
        let mut registrations = Vec::new();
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
                registrations.push((LoginItem::Background, old, new));
            }
            // Only the desktop can register the app with the OS. Anyone else
            // saving a whole snapshot keeps what is on disk.
            let old = disk.general.auto_start;
            if !desktop {
                next.general.auto_start = old;
            } else if old != next.general.auto_start {
                registrations.push((LoginItem::App, old, next.general.auto_start));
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
        let mut applied = Vec::new();
        let mut result = Ok(());
        for (item, old, new) in registrations {
            result = register(item, new);
            if result.is_err() {
                break;
            }
            applied.push((item, old));
        }
        if let Err(error) = result.and_then(|()| self.save_to_file(&next)) {
            for (item, old) in applied {
                register(item, old)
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
#[path = "settings_account_dirs_tests.rs"]
mod account_dirs_tests;

#[cfg(test)]
#[path = "settings_service_tests.rs"]
mod tests;
