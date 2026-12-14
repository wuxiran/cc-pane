//! cc-panes-web 打开 data.db 的方式（docs/123 §5.3，S2b）。
//!
//! 桌面随附启动的 web 和桌面共用同一个 data.db，同版本发布，迁移归桌面：web 以
//! follower 身份打开（`Database::open_follower_with`），不跑迁移、不写 `schema_migrations`。
//! 库比 web 需要的旧（桌面还没升级完）或比 web 新时，web 只读打开并提示先启动桌面。
//!
//! 回退开关 `CCPANES_WEB_DB_MODE` / `--db-mode`：
//! - `auto`（默认）：桌面随附（带 companion 标记：`--companion` 或桌面无条件设置的
//!   `CCPANES_WEB_COMPANION=1`）时用 follower；独立部署（Docker、`--headless` 远程服务器）
//!   没有桌面替它迁移，仍按旧行为迁移；
//! - `follower`：强制 follower；
//! - `migrate`：回退到旧行为（`Database::new`，打开即迁移）。

use std::path::Path;
use std::sync::Arc;

use cc_panes_core::models::storage_health::{StorageComponent, StorageHealth};
use cc_panes_core::repository::{
    Database, FollowerAccess, FollowerOpenError, FollowerOptions, HostPlatform, ReadOnlyReason,
    WhenOlder, LATEST_SCHEMA_VERSION,
};
use cc_panes_core::services::MemoryService;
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

/// 桌面拉起随附 web 时无条件设置的标记（`web_access_lifecycle.rs` 的 `WEB_COMPANION_ENV`）。
///
/// 不用 `CCPANES_APP_INSTANCE_ID` 判断：桌面只在 daemon manifest 存在时才设它，
/// 会话共享关闭时随附 web 会被误判为独立部署而自己迁移共享库。
pub const COMPANION_ENV: &str = "CCPANES_WEB_COMPANION";

/// 标记值是否表示「随附」。只认 `1`，其他值（含空串）一律不算。
pub fn companion_marker_set(value: Option<&std::ffi::OsStr>) -> bool {
    value.is_some_and(|value| value == "1")
}

/// 读取并**从本进程环境删除** companion 标记，防止它传给 web 拉起的终端会话、
/// 再被会话里手动启动的独立 cc-panes-web 继承。必须在 tokio runtime 起来之前调用
/// （此时进程还是单线程，改环境变量是安全的）。
pub fn take_companion_marker_from_env() -> bool {
    let value = std::env::var_os(COMPANION_ENV);
    std::env::remove_var(COMPANION_ENV);
    companion_marker_set(value.as_deref())
}

/// 打开结果。
pub struct WebDatabase {
    pub database: Arc<Database>,
    pub mode: EffectiveDbMode,
    pub access: FollowerAccess,
    /// 库在 WSL drvfs 上（只可能出现在 migrate 模式：follower 直接拒绝）。
    pub on_drvfs: bool,
}

/// 按 `mode` 打开 web 的主库。
///
/// drvfs 策略：follower 模式直接拒绝（[`FollowerOpenError::OnDrvfs`]）；migrate 模式
/// **只告警不拒绝**——独立部署的 WSL web 读 Windows 桌面数据目录（`/mnt/c/...`）是现有的
/// 用法，直接拒绝会让它起不来；告警写日志并在返回值里标出 `on_drvfs`。
pub fn open_web_database(
    path: &Path,
    mode: EffectiveDbMode,
    platform: HostPlatform,
) -> anyhow::Result<WebDatabase> {
    match mode {
        EffectiveDbMode::Migrate => {
            info!(path = %path.display(), env = DB_MODE_ENV, "Opening database with migrations (migrate mode)");
            let on_drvfs = platform.is_on_drvfs(path);
            if on_drvfs {
                warn!(
                    path = %path.display(),
                    "data.db is on WSL drvfs: SQLite WAL is NOT safe there (shared memory over 9p). \
                     Move the data directory to native Linux storage (e.g. --data-dir ~/.cc-panes) \
                     or run cc-panes-web on Windows."
                );
            }
            let database = Database::new(path.to_path_buf())
                .map_err(|error| anyhow::anyhow!(error.to_string()))?;
            Ok(WebDatabase {
                database: Arc::new(database),
                mode,
                access: FollowerAccess::ReadWrite,
                on_drvfs,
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
            .map_err(|error| anyhow::anyhow!(follower_open_hint(&error)))?;
            if let FollowerAccess::ReadOnly(reason) = follower.access {
                warn_read_only(path, follower.schema_version, reason);
            }
            Ok(WebDatabase {
                database: Arc::new(follower.database),
                mode,
                access: follower.access,
                on_drvfs: false,
            })
        }
    }
}

/// follower 打不开时给用户的处理办法。drvfs 单独给：`migrate` 绕过检查也不会让 drvfs 上的 WAL 变安全。
pub fn follower_open_hint(error: &FollowerOpenError) -> String {
    match error {
        FollowerOpenError::OnDrvfs { .. } => format!(
            "{error}. Move the CC-Panes data directory to native Linux storage \
             (for example --data-dir ~/.cc-panes inside WSL) or run cc-panes-web on Windows; \
             {DB_MODE_ENV}=migrate does not make WAL on drvfs safe."
        ),
        _ => format!(
            "{error} (set {DB_MODE_ENV}=migrate to let cc-panes-web migrate the database itself)"
        ),
    }
}

/// 两个路径是否指向同一个文件：解析符号链接和 `..`；文件不存在时按父目录解析；
/// Unix 上两者都存在时再比 (dev, inode)，硬链接也算。
pub fn same_file(a: &Path, b: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if let (Ok(ma), Ok(mb)) = (std::fs::metadata(a), std::fs::metadata(b)) {
            return ma.dev() == mb.dev() && ma.ino() == mb.ino();
        }
    }
    match (resolve_path(a), resolve_path(b)) {
        (Some(a), Some(b)) => a == b,
        _ => false,
    }
}

fn resolve_path(path: &Path) -> Option<std::path::PathBuf> {
    if let Ok(real) = std::fs::canonicalize(path) {
        return Some(real);
    }
    let parent = std::fs::canonicalize(path.parent()?).ok()?;
    Some(parent.join(path.file_name()?))
}

/// 打开记忆库。`general.memoryDbPath` 解析到 data.db 本身（直接或经符号链接）时拒绝：
/// 那会对 data.db 开第二条可写连接、在里面建记忆表，绕过 follower 的只读和窗口守卫。
/// 打不开或被拒时退回内存库，并登记到 `health`（前端存储告警）。
pub fn open_memory_service(
    memory_db_path: &Path,
    data_db_path: &Path,
    health: &StorageHealth,
) -> MemoryService {
    let opened = if same_file(memory_db_path, data_db_path) {
        Err(format!(
            "memory db path resolves to the main database {}; refusing to open it as the memory db",
            data_db_path.display()
        ))
    } else {
        MemoryService::new(memory_db_path.to_path_buf())
    };
    opened.unwrap_or_else(|error| {
        tracing::error!(
            path = %memory_db_path.display(),
            "MemoryService init failed: {}, using IN-MEMORY fallback: memories will NOT be saved",
            error
        );
        health.record_fallback(StorageComponent::Memory, memory_db_path, &error);
        MemoryService::new_memory().expect("MemoryService fallback failed")
    })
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
