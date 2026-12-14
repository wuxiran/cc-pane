//! cc-panes-web 打开 data.db 的方式（docs/123 §5.3，S2b）。
//!
//! 桌面随附启动的 web 和桌面共用同一个 data.db，同版本发布，迁移归桌面：web 以
//! follower 身份打开（`Database::open_follower_with`），不跑迁移、不写 `schema_migrations`。
//! 库比 web 需要的旧（桌面还没升级完）或比 web 新时，web 只读打开并提示先启动桌面。
//!
//! 回退开关 `CCPANES_WEB_DB_MODE` / `--db-mode`：
//! - `auto`（默认）：桌面随附（带 `--app-instance-id` / `CCPANES_APP_INSTANCE_ID`）时用
//!   follower；独立部署（Docker、`--headless` 远程服务器）没有桌面替它迁移，仍按旧行为迁移；
//! - `follower`：强制 follower；
//! - `migrate`：回退到旧行为（`Database::new`，打开即迁移）。

use std::path::Path;
use std::sync::Arc;

use cc_panes_core::repository::{
    Database, FollowerAccess, FollowerOptions, HostPlatform, ReadOnlyReason, WhenOlder,
    LATEST_SCHEMA_VERSION,
};
use tracing::{info, warn};

/// 回退开关的环境变量名。
pub const DB_MODE_ENV: &str = "CCPANES_WEB_DB_MODE";

/// web 需要的最老 schema。web 和桌面同版本发布，所以就是本二进制的最新迁移版本；
/// 窗口上限同为 [`LATEST_SCHEMA_VERSION`]。
pub const WEB_MIN_SCHEMA_VERSION: i64 = LATEST_SCHEMA_VERSION;

/// `--db-mode` / `CCPANES_WEB_DB_MODE` 的取值。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, clap::ValueEnum)]
pub enum DbMode {
    /// 桌面随附时 follower，独立部署时 migrate。
    #[default]
    Auto,
    /// 只以 follower 打开，从不迁移。
    Follower,
    /// 回退：打开即迁移（S2b 之前的行为）。
    Migrate,
}

/// 解析后的实际打开方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EffectiveDbMode {
    Follower,
    Migrate,
}

impl DbMode {
    pub fn resolve(self, desktop_companion: bool) -> EffectiveDbMode {
        match self {
            Self::Follower => EffectiveDbMode::Follower,
            Self::Migrate => EffectiveDbMode::Migrate,
            Self::Auto if desktop_companion => EffectiveDbMode::Follower,
            Self::Auto => EffectiveDbMode::Migrate,
        }
    }
}

/// 桌面随附启动时一定带非空的 `--app-instance-id`（`web_access_lifecycle.rs`），独立部署不带。
pub fn is_desktop_companion(app_instance_id: Option<&str>) -> bool {
    app_instance_id.is_some_and(|id| !id.trim().is_empty())
}

/// 打开结果。
pub struct WebDatabase {
    pub database: Arc<Database>,
    pub mode: EffectiveDbMode,
    pub access: FollowerAccess,
}

/// 按 `mode` 打开 web 的主库。`platform` 只在 follower 模式下用于 drvfs 拒绝。
pub fn open_web_database(
    path: &Path,
    mode: EffectiveDbMode,
    platform: HostPlatform,
) -> anyhow::Result<WebDatabase> {
    match mode {
        EffectiveDbMode::Migrate => {
            info!(path = %path.display(), env = DB_MODE_ENV, "Opening database with migrations (migrate mode)");
            let database = Database::new(path.to_path_buf())
                .map_err(|error| anyhow::anyhow!(error.to_string()))?;
            Ok(WebDatabase {
                database: Arc::new(database),
                mode,
                access: FollowerAccess::ReadWrite,
            })
        }
        EffectiveDbMode::Follower => {
            let follower = Database::open_follower_with(
                path,
                FollowerOptions {
                    window: WEB_MIN_SCHEMA_VERSION..=LATEST_SCHEMA_VERSION,
                    when_older: WhenOlder::ReadOnly,
                    platform,
                },
            )
            .map_err(|error| {
                anyhow::anyhow!("{error} (set {DB_MODE_ENV}=migrate to let cc-panes-web migrate the database itself)")
            })?;
            if let FollowerAccess::ReadOnly(reason) = follower.access {
                warn_read_only(path, follower.schema_version, reason);
            }
            Ok(WebDatabase {
                database: Arc::new(follower.database),
                mode,
                access: follower.access,
            })
        }
    }
}

fn warn_read_only(path: &Path, found: i64, reason: ReadOnlyReason) {
    let hint = match reason {
        ReadOnlyReason::SchemaOlder => {
            "数据库版本旧于本 web 服务：先启动桌面完成升级 (start the desktop app to upgrade the database)"
        }
        ReadOnlyReason::SchemaNewer => {
            "数据库已被更新的桌面升级：请升级 cc-panes-web (the database was upgraded by a newer desktop)"
        }
    };
    warn!(
        path = %path.display(),
        found,
        min = WEB_MIN_SCHEMA_VERSION,
        max = LATEST_SCHEMA_VERSION,
        env = DB_MODE_ENV,
        "cc-panes-web opened the database READ-ONLY: {hint}"
    );
}

#[cfg(test)]
#[path = "db_open_tests.rs"]
mod tests;
