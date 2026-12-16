//! 配置文件缓存：按磁盘指纹热重载、解析与旧数据迁移。

use super::LaunchProfileService;
use crate::models::launch_profile::LaunchProfileConfig;
use anyhow::{Context, Result};
use std::path::Path;
use std::sync::MutexGuard;
use std::time::{Duration, Instant, SystemTime};

/// 读路径上「看一眼文件有没有变」的最小间隔：常驻 daemon 每次建会话都会解析 profile，
/// 1 秒内重复 stat 没有意义。
pub(super) const RELOAD_CHECK_INTERVAL: Duration = Duration::from_secs(1);

/// 配置文件指纹（mtime + 长度），用来判断磁盘上的 launch-profiles.json 是否被别的进程改过。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct FileStamp {
    modified: Option<SystemTime>,
    len: u64,
}

impl FileStamp {
    pub(super) fn read(path: &Path) -> Option<Self> {
        let metadata = std::fs::metadata(path).ok()?;
        Some(Self {
            modified: metadata.modified().ok(),
            len: metadata.len(),
        })
    }
}

/// 内存里的配置 + 它对应的磁盘指纹。
///
/// 同一份 launch-profiles.json 会被多个进程各自持有一份 `LaunchProfileService`
/// （桌面端、常驻终端 daemon、cc-panes-web、cc-panes-ctl……）。daemon 为了保住会话会跨桌面重启
/// 存活好几天，只在启动时读一次就会一直用旧列表——用户在桌面端新建的默认配置（如 YOLO）
/// 永远到不了 daemon。所以读路径上按指纹变化热重载。
pub(super) struct CachedConfig {
    pub(super) config: LaunchProfileConfig,
    pub(super) stamp: Option<FileStamp>,
    pub(super) last_check: Option<Instant>,
}

impl LaunchProfileService {
    /// 取配置锁，并在需要时先从磁盘热重载（见 [`CachedConfig`]）。
    /// `force` 跳过节流（写入前用，避免覆盖别的进程刚写进去的改动）。
    pub(super) fn fresh_config(&self, force: bool) -> MutexGuard<'_, CachedConfig> {
        let mut cached = self
            .config
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let now = Instant::now();
        let due = force
            || cached
                .last_check
                .is_none_or(|last| now.duration_since(last) >= self.reload_check_interval);
        if !due {
            return cached;
        }
        cached.last_check = Some(now);
        let Some(stamp) = FileStamp::read(&self.config_path) else {
            // 文件不见了（或暂时读不到元数据）：保留最后一份好配置。
            return cached;
        };
        if cached.stamp == Some(stamp) {
            return cached;
        }
        // 无论解析成败都记下这个指纹：坏文件不必每秒重复解析，写完后指纹会再变。
        cached.stamp = Some(stamp);
        match Self::load_from_file(&self.config_path) {
            Ok(config) => {
                tracing::info!(
                    path = %self.config_path.display(),
                    profiles = config.profiles.len(),
                    "launch profiles changed on disk; reloaded"
                );
                cached.config = config;
            }
            Err(error) => {
                tracing::warn!(
                    path = %self.config_path.display(),
                    error = %format!("{error:#}"),
                    "launch profiles changed on disk but failed to parse; keeping last good config"
                );
            }
        }
        cached
    }

    /// 本进程刚写完配置文件：记下新指纹，避免下一次读把自己的写入当成外部改动再解析一遍。
    pub(super) fn mark_written(&self, cached: &mut CachedConfig) {
        cached.stamp = FileStamp::read(&self.config_path);
        cached.last_check = Some(Instant::now());
    }

    pub(super) fn load_from_file(path: &Path) -> Result<LaunchProfileConfig> {
        if !path.exists() {
            return Ok(LaunchProfileConfig::default());
        }
        let content = std::fs::read_to_string(path)
            .with_context(|| format!("Failed to read {}", path.display()))?;
        if content.trim().is_empty() {
            return Ok(LaunchProfileConfig::default());
        }
        let mut config: LaunchProfileConfig =
            serde_json::from_str(&content).with_context(|| "Failed to parse launch profiles")?;
        Self::migrate_to_runtime_agnostic(&mut config);
        Ok(config)
    }

    /// 运行配置不再区分运行位置：一份配置在本机 / WSL / SSH 通用，环境差异由启动链路适配。
    /// 旧数据可能按运行位置各存了一份默认（如「本机默认」+「WSL 默认」），清掉 runtime 后
    /// 同一 CLI 会出现多个默认——只保留一个：原本不限运行位置的优先，其次是本机的，再其次按顺序。
    /// 只改内存；下次任何写入时随整份配置落盘。返回是否有改动。
    pub(crate) fn migrate_to_runtime_agnostic(config: &mut LaunchProfileConfig) -> bool {
        let mut changed = false;
        let rank = |runtime: Option<&str>| match runtime {
            None => 0,
            Some("local") => 1,
            Some(_) => 2,
        };
        let mut defaults: Vec<usize> = config
            .profiles
            .iter()
            .enumerate()
            .filter(|(_, profile)| profile.is_default)
            .map(|(index, _)| index)
            .collect();
        defaults.sort_by_key(|&index| {
            (
                rank(config.profiles[index].target_runtime.as_deref()),
                index,
            )
        });
        let mut kept: Vec<Vec<String>> = Vec::new();
        for index in defaults {
            let tools = config.profiles[index].target_tools.clone();
            if kept
                .iter()
                .any(|kept_tools| Self::target_tools_overlap(kept_tools, &tools))
            {
                config.profiles[index].is_default = false;
                changed = true;
            } else {
                kept.push(tools);
            }
        }
        for profile in &mut config.profiles {
            if profile.target_runtime.take().is_some() {
                changed = true;
            }
        }
        changed
    }
}
