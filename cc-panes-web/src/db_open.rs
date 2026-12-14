//! cc-panes-web 打开 data.db 的方式（docs/123 §5.3，「S2b 记录」）。
//!
//! 桌面随附启动的 web 和桌面共用同一个 data.db、同版本发布，迁移归桌面。随附模式下：
//! 1. 先以 follower 探测（`Database::open_follower_with`，窗口 = 本二进制的最新版本）：
//!    不迁移、不建 `schema_migrations`、不建库；drvfs、库不存在、空主库、非 WAL 都在这里拒绝；
//! 2. 再用 `Database::open_companion` 给现有仓储开一条普通连接（它们都调 `connection()`，
//!    follower 不交出裸连接；逐个仓储改造留给 S10）：同样不迁移，打开时 `query_only = ON`；
//! 3. 核对这条连接打开的确实是 data.db 本身（不是内存库、不是别的文件）；
//! 4. 库在窗口内才放开写；库比 web 旧时只读，提示「先启动桌面完成升级」，
//!    写路由由 [`crate::route_policy`] 拒绝，见 [`crate::db_access`]。
//!
//! 回退开关 `CCPANES_WEB_DB_MODE` / `--db-mode`：
//! - `auto`（默认）：随附（`--companion` 或桌面无条件设置的 `CCPANES_WEB_COMPANION=1`）时
//!   follower，独立部署（Docker、`--headless` 远程）没有桌面替它迁移，照旧打开即迁移；
//! - `follower`：强制随附方式；
//! - `migrate`：回退到 S2b 之前的行为（`Database::new`，打开即迁移，不门控）。

use std::path::{Path, PathBuf};
use std::sync::Arc;

use cc_panes_core::models::storage_health::{StorageComponent, StorageHealth};
use cc_panes_core::repository::{
    Database, FollowerAccess, FollowerOpenError, FollowerOptions, FollowerStatus, HostPlatform,
    ReadOnlyReason, WhenOlder, LATEST_SCHEMA_VERSION,
};
use cc_panes_core::services::MemoryService;
use tracing::{info, warn};

use crate::db_access::DbAccess;

/// 回退开关的环境变量名。
pub const DB_MODE_ENV: &str = "CCPANES_WEB_DB_MODE";

/// web 需要的最老 schema。web 和桌面同版本发布，所以就是本二进制的最新迁移版本；
/// 窗口上限同为 [`LATEST_SCHEMA_VERSION`]。
pub const WEB_MIN_SCHEMA_VERSION: i64 = LATEST_SCHEMA_VERSION;

/// web 的 schema 窗口。
pub fn web_schema_window() -> std::ops::RangeInclusive<i64> {
    WEB_MIN_SCHEMA_VERSION..=LATEST_SCHEMA_VERSION
}

/// `--db-mode` / `CCPANES_WEB_DB_MODE` 的取值。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, clap::ValueEnum)]
pub enum DbMode {
    /// 桌面随附时 follower，独立部署时 migrate。
    #[default]
    Auto,
    /// 以随附方式打开（不迁移，库不在窗口内时只读）。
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
/// 不用 `CCPANES_APP_INSTANCE_ID` 判断：桌面只在 daemon manifest 存在时才设它。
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
    /// 写入门控。migrate 模式为不受限。
    pub access: DbAccess,
    /// 库在 WSL drvfs 上（只可能出现在 migrate 模式：follower 直接拒绝）。
    pub on_drvfs: bool,
}

/// 随附模式拒绝的路径：内存库、URI、相对路径。follower / companion 连接都不走 URI 解析，
/// 这里提前给出清楚的错误，而不是让 SQLite 静默打开一个内存库或 cwd 下的别的文件。
pub fn check_companion_db_path(path: &Path) -> anyhow::Result<()> {
    let text = path.to_string_lossy();
    if text.is_empty() || text == ":memory:" || text.starts_with("file:") {
        anyhow::bail!(
            "refusing to open {text:?} as data.db in companion mode: in-memory and URI databases \
             are not the desktop's data.db"
        );
    }
    if !path.is_absolute() {
        anyhow::bail!(
            "refusing to open a relative data.db path in companion mode: {}",
            path.display()
        );
    }
    Ok(())
}

/// 按 `mode` 打开 web 的主库。
///
/// drvfs 策略：follower 模式直接拒绝（[`FollowerOpenError::OnDrvfs`]）；migrate 模式
/// **只告警不拒绝**——独立部署的 WSL web 读 Windows 桌面数据目录（`/mnt/c/...`）是现有的
/// 用法，直接拒绝会让它起不来。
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
                access: DbAccess::unrestricted(),
                on_drvfs,
            })
        }
        EffectiveDbMode::Follower => open_companion_database(path, platform),
    }
}

fn open_companion_database(path: &Path, platform: HostPlatform) -> anyhow::Result<WebDatabase> {
    check_companion_db_path(path)?;
    let window = web_schema_window();
    // follower 探测：窗口、drvfs、库不存在、空主库、非 WAL。不迁移；探测完就关掉。
    let probe = Database::open_follower_with(
        path,
        FollowerOptions {
            window: window.clone(),
            when_older: WhenOlder::ReadOnly,
            platform,
        },
    )
    .map_err(|error| anyhow::anyhow!(follower_open_hint(&error)))?;
    let initial = FollowerStatus {
        schema_version: probe.schema_version,
        min: *window.start(),
        max: *window.end(),
        access: probe.access,
    };
    drop(probe);

    let database = Arc::new(
        Database::open_companion(path).map_err(|error| anyhow::anyhow!(error.to_string()))?,
    );
    ensure_opened_file_is(&database, path)?;
    let access = DbAccess::companion(database.clone(), window, initial)
        .map_err(|error| anyhow::anyhow!(error.to_string()))?;
    let status = access.status().unwrap_or(initial);
    if let FollowerAccess::ReadOnly(reason) = status.access {
        warn_read_only(path, status.schema_version, reason);
    }
    Ok(WebDatabase {
        database,
        mode: EffectiveDbMode::Follower,
        access,
        on_drvfs: false,
    })
}

/// 打开的连接确实落在 `path` 这个文件上（不是内存库、临时库或别的文件）。
pub fn ensure_opened_file_is(database: &Database, path: &Path) -> anyhow::Result<()> {
    let opened = database
        .main_database_file()
        .map_err(|error| anyhow::anyhow!(error.to_string()))?;
    match opened {
        Some(opened) if same_file(&opened, path) => Ok(()),
        Some(opened) => anyhow::bail!(
            "data.db connection opened {} instead of {}",
            opened.display(),
            path.display()
        ),
        None => anyhow::bail!(
            "data.db connection for {} is an in-memory database",
            path.display()
        ),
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
            "{error} (start the CC-Panes desktop app first, or set {DB_MODE_ENV}=migrate to let \
             cc-panes-web create and migrate the database itself)"
        ),
    }
}

/// 两个路径是否指向同一个文件：两者都存在时比文件身份，硬链接也算；否则解析符号链接和
/// `..`（文件不存在时按父目录解析）后比较。
///
/// **Unix 上绝不打开文件**（Codex S2b 第二轮 CRITICAL）：随附连接打开之后还会用它比较
/// data.db，而 POSIX 记录锁按进程计，关闭本进程对 data.db 的**任何** fd 都会丢掉 SQLite
/// 连接持有的锁（sqlite.org/howtocorrupt.html §2.2），桌面就可能在随附连接还活着时
/// checkpoint 并删掉 `-wal`。所以 Unix 上只用 `stat`（`std::fs::metadata`）比 (dev, inode)。
/// Windows 的锁（`LockFileEx`）按句柄计，没有这个问题，用 `same-file` 比（卷序列号, 文件索引）。
pub fn same_file(a: &Path, b: &Path) -> bool {
    if let Some(same) = same_identity(a, b) {
        return same;
    }
    match (resolve_path(a), resolve_path(b)) {
        (Some(a), Some(b)) => a == b,
        _ => false,
    }
}

/// 两者都存在时按文件身份比较；任一不存在（或取不到身份）时 `None`。
#[cfg(unix)]
pub(crate) fn same_identity(a: &Path, b: &Path) -> Option<bool> {
    use std::os::unix::fs::MetadataExt;
    let (ma, mb) = (std::fs::metadata(a).ok()?, std::fs::metadata(b).ok()?);
    Some(ma.dev() == mb.dev() && ma.ino() == mb.ino())
}

#[cfg(windows)]
pub(crate) fn same_identity(a: &Path, b: &Path) -> Option<bool> {
    same_file::is_same_file(a, b).ok()
}

#[cfg(not(any(unix, windows)))]
pub(crate) fn same_identity(_a: &Path, _b: &Path) -> Option<bool> {
    None
}

fn resolve_path(path: &Path) -> Option<PathBuf> {
    if let Ok(real) = std::fs::canonicalize(path) {
        return Some(real);
    }
    let parent = std::fs::canonicalize(path.parent()?).ok()?;
    Some(parent.join(path.file_name()?))
}

/// SQLite 会不会把这个文件名当成 URI：`MemoryDatabase::new` 用 `Connection::open`，
/// 默认开着 URI 解析，`file:` 开头的名字会被解析成 URI（可以指向 data.db 本身），
/// 文件系统层面的比较对它无效，所以随附模式下直接拒绝。
fn is_sqlite_uri(path: &Path) -> bool {
    let text = path.to_string_lossy();
    text.get(..5)
        .is_some_and(|head| head.eq_ignore_ascii_case("file:"))
}

/// 打开记忆库。随附模式下 `general.memoryDbPath` 是 SQLite URI（`file:`），或解析到 data.db
/// 本身（直接、经符号链接或硬链接）时拒绝：那会对 data.db 开第二条不受门控的可写连接、在里面建记忆表。
/// 打不开或被拒时退回内存库，并登记到 `health`（前端存储告警）——这与今天记忆库打不开时
/// 的退路相同，且会被明确上报，不是静默的。
pub fn open_memory_service(
    memory_db_path: &Path,
    data_db_path: &Path,
    mode: EffectiveDbMode,
    health: &StorageHealth,
) -> MemoryService {
    let opened = if mode == EffectiveDbMode::Follower && is_sqlite_uri(memory_db_path) {
        Err(
            "memory db path is a SQLite URI; companion mode only accepts a plain \
             file path for the memory db"
                .to_string(),
        )
    } else if mode == EffectiveDbMode::Follower && same_file(memory_db_path, data_db_path) {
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
    warn!(
        path = %path.display(),
        found,
        min = WEB_MIN_SCHEMA_VERSION,
        max = LATEST_SCHEMA_VERSION,
        env = DB_MODE_ENV,
        "cc-panes-web opened the database READ-ONLY: {}",
        crate::db_access::read_only_hint(reason)
    );
}

#[cfg(test)]
#[path = "db_open_tests.rs"]
mod tests;

/// 测试夹具：桌面建好的 data.db。
#[cfg(test)]
pub(crate) mod fixtures {
    use std::path::{Path, PathBuf};

    use cc_panes_core::repository::{Database, LATEST_SCHEMA_VERSION};

    /// 临时目录 + 里面一个桌面迁到最新的 data.db。`Drop` 时删目录。
    pub struct DesktopDb {
        pub root: PathBuf,
        pub path: PathBuf,
    }

    impl Drop for DesktopDb {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    impl DesktopDb {
        pub fn new(name: &str) -> Self {
            let root = std::env::temp_dir().join(format!(
                "cc-panes-web-db-{name}-{}-{}",
                std::process::id(),
                rand::random::<u64>()
            ));
            std::fs::create_dir_all(&root).expect("root");
            let root = std::fs::canonicalize(root).expect("canonical root");
            let path = root.join("data.db");
            drop(Database::new(path.clone()).expect("desktop db"));
            Self { root, path }
        }

        /// 「桌面还没升级完」：删掉最新一行迁移记录。
        pub fn older(name: &str) -> Self {
            let db = Self::new(name);
            set_version(&db.path, LATEST_SCHEMA_VERSION - 1);
            db
        }
    }

    /// 桌面把库的 `MAX(version)` 改成 `version`：删掉更高的记录、补上这一行
    /// （高于最新时模拟更新的桌面迁过）。
    pub fn set_version(path: &Path, version: i64) {
        let conn = desktop_connection(path);
        conn.connection()
            .expect("conn")
            .execute(
                "DELETE FROM schema_migrations WHERE version > ?1",
                [version],
            )
            .expect("trim");
        conn.connection()
            .expect("conn")
            .execute(
                "INSERT OR IGNORE INTO schema_migrations (version, description) VALUES (?1, 'test')",
                [version],
            )
            .expect("set version");
    }

    /// 桌面侧的一条独立连接（不跑迁移，不门控）。
    fn desktop_connection(path: &Path) -> Database {
        let db = Database::open_companion(path).expect("desktop-side connection");
        db.set_query_only(false).expect("writable");
        db
    }
}
