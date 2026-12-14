//! data.db 的 follower 打开方式（docs/123 §5.3、§5.4，S2）。
//!
//! 「迁移只由桌面跑」要成立，其他进程（cc-panes-web、route B 的 daemon 宿主）
//! 就不能用 [`Database::new`]——它总是建 `schema_migrations` 并跑迁移。follower：
//! - **不跑迁移，不建、不写 `schema_migrations`**，只读出当前 schema 版本；
//! - 按调用方给的窗口 `[min, max]` 决定能否打开、以什么权限打开：
//!   - 版本 < min：默认返回 [`FollowerOpenError::SchemaTooOld`]；
//!     调用方可以用 [`WhenOlder::ReadOnly`] 改为只读打开（cc-panes-web 的降级路径）；
//!   - 版本 > max（新桌面迁过、旧二进制还活着）：只读打开，
//!     [`FollowerAccess::ReadOnly`] + [`ReadOnlyReason::SchemaNewer`]，调用方据此不当宿主；
//!   - 在窗口内：读写打开，不改 `journal_mode`（库必须已经是 WAL，否则
//!     [`FollowerOpenError::NotWal`]），连接级参数与 `Database::new` 相同。
//! - 跑在 WSL 里、库文件落在 drvfs（`/mnt/<盘符>/…`，或 `/proc/mounts` 里登记的
//!   drvfs 挂载点）上时直接拒绝：WAL 依赖共享内存，drvfs 上不安全（docs/123 §3.8）。
//!
//! 写入保证（docs/123「S2 记录」有完整说明）：
//! - 探测版本用 `SQLITE_OPEN_READ_ONLY` 连接；窗口外留用这条只读连接；
//! - 所有连接都设 `SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE`，关闭时不 checkpoint；
//! - 读写连接平时 `query_only = ON`，**唯一**的写入口是 [`Database::follower_write_tx`]：
//!   `BEGIN IMMEDIATE` 后在事务内重读版本，不在窗口内就回滚并返回
//!   [`FollowerWriteError::OutOfWindow`]。follower 的写者（S8 的 daemon）必须用它；
//! - 打开或换句柄后核对 `is_readonly`，SQLite 静默退回只读时报只读；
//! - [`Database::refresh_follower`] 在只读 / 读写句柄间切换，失败时按不可写处理。

use super::{Database, MIGRATIONS};
use crate::utils::error::AppError;
use rusqlite::Connection;
use std::collections::HashMap;
use std::ops::RangeInclusive;
use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;
use tracing::{info, warn};

/// 本二进制编译进来的最新 schema 版本（= `MIGRATIONS` 最后一项）。
/// 新增迁移时自动跟着变，不需要手改。
pub const LATEST_SCHEMA_VERSION: i64 = MIGRATIONS[MIGRATIONS.len() - 1].version;

/// route B 的 daemon 宿主依赖的最老 schema（窗口下限）。
///
/// 现在取 V54：S4 的 `workflow_tasks.launch_epoch` / `launch_started_at`（在途启动 fencing，
/// docs/123 §5.6）。S8b-R 起 daemon 经 follower 认领 / 结算工作流任务，这些 SQL 读写这两列；
/// V53 的库能拿租约却结算不了自己认领的任务（Codex S8b-R 第一轮第 3 条），所以不当宿主。
/// V53 的 `orchestration_leases`（S1 租约）和 V51 的 claim 世代 CAS 随之包含在内。
/// 窗口上限是 [`LATEST_SCHEMA_VERSION`]，随 `MIGRATIONS` 自动前进。
pub const DAEMON_FOLLOWER_MIN_SCHEMA_VERSION: i64 = 54;

const _: () = assert!(DAEMON_FOLLOWER_MIN_SCHEMA_VERSION <= LATEST_SCHEMA_VERSION);

/// daemon 以 follower 打开 data.db 时用的窗口（docs/123 §5.4）。
pub fn daemon_follower_window() -> RangeInclusive<i64> {
    DAEMON_FOLLOWER_MIN_SCHEMA_VERSION..=LATEST_SCHEMA_VERSION
}

/// 一个 schema 版本相对窗口的位置。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SchemaPosition {
    /// 低于下限：桌面还没迁到本二进制需要的版本。
    Older,
    InWindow,
    /// 高于上限：更新的桌面已经迁过了。
    Newer,
}

impl SchemaPosition {
    pub fn classify(version: i64, window: &RangeInclusive<i64>) -> Self {
        if version < *window.start() {
            Self::Older
        } else if version > *window.end() {
            Self::Newer
        } else {
            Self::InWindow
        }
    }
}

/// 只读的原因。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadOnlyReason {
    /// 库比窗口下限旧，调用方选了 [`WhenOlder::ReadOnly`]。
    SchemaOlder,
    /// 库比窗口上限新。
    SchemaNewer,
    /// 版本已在窗口内，但库不是 WAL（只在 `refresh_follower` 升级时出现；打开时直接报 `NotWal`）。
    NotWal,
    /// 版本在窗口内，但 SQLite 拿不到可写句柄（文件或目录不可写时它会静默退回只读）。
    FileNotWritable,
    /// 最近一次重查版本失败：状态未知，一律按不可写处理。
    VerificationFailed,
    /// 读写权限正在切换（cc-panes-web 的「待只读」已排上、在途写请求还没结束）：
    /// 这一刻不放行新的写入，切换完成后重试即可。只由 web 的写入准入报出。
    Switching,
}

/// follower 连接的权限。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FollowerAccess {
    ReadWrite,
    ReadOnly(ReadOnlyReason),
}

/// 库比窗口下限旧时怎么办。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WhenOlder {
    /// 返回 [`FollowerOpenError::SchemaTooOld`]（daemon 用）。
    #[default]
    Reject,
    /// 只读打开（cc-panes-web 用：提示「先启动桌面完成升级」）。
    ReadOnly,
}

/// 平台探测结果。抽出来是为了在非 WSL 机器上也能测 drvfs 拒绝。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HostPlatform {
    /// 当前进程跑在 WSL 里。
    pub under_wsl: bool,
    /// `/proc/mounts` 里类型为 drvfs 的挂载点（WSL1 `drvfs`、WSL2 `9p` + `aname=drvfs`）。
    /// 覆盖 `wsl.conf` 改过 automount root、不在 `/mnt` 下的情况。
    pub drvfs_mounts: Vec<PathBuf>,
}

impl HostPlatform {
    /// 探测当前进程所在的平台。
    pub fn detect() -> Self {
        let under_wsl = std::fs::read_to_string("/proc/sys/kernel/osrelease")
            .map(|release| is_wsl_kernel_release(&release))
            .unwrap_or(false);
        if !under_wsl {
            return Self::default();
        }
        let drvfs_mounts = std::fs::read_to_string("/proc/mounts")
            .map(|mounts| parse_drvfs_mounts(&mounts))
            .unwrap_or_default();
        Self {
            under_wsl,
            drvfs_mounts,
        }
    }

    /// 这个路径在 WSL 的 drvfs 上吗？非 WSL 恒为 false。
    ///
    /// 先按字面判断，再按解析符号链接后的真实路径判断（`~/data -> /mnt/c/...`）。
    pub fn is_on_drvfs(&self, path: &Path) -> bool {
        if !self.under_wsl {
            return false;
        }
        if self.is_drvfs_lexical(path) {
            return true;
        }
        resolve_existing(path).is_some_and(|real| self.is_drvfs_lexical(&real))
    }

    fn is_drvfs_lexical(&self, path: &Path) -> bool {
        is_mnt_drive_path(path) || self.drvfs_mounts.iter().any(|m| path.starts_with(m))
    }
}

/// 解析符号链接：文件存在就解析文件本身，否则解析父目录再拼回文件名。
fn resolve_existing(path: &Path) -> Option<PathBuf> {
    if let Ok(real) = std::fs::canonicalize(path) {
        return Some(real);
    }
    let parent = std::fs::canonicalize(path.parent()?).ok()?;
    Some(parent.join(path.file_name()?))
}

fn is_wsl_kernel_release(release: &str) -> bool {
    let release = release.to_ascii_lowercase();
    release.contains("microsoft") || release.contains("wsl")
}

/// `/mnt/<单个字母>` 或其下的路径。
fn is_mnt_drive_path(path: &Path) -> bool {
    let mut components = path.components();
    if components.next() != Some(Component::RootDir) {
        return false;
    }
    if components.next() != Some(Component::Normal("mnt".as_ref())) {
        return false;
    }
    match components.next() {
        Some(Component::Normal(drive)) => {
            let drive = drive.to_string_lossy();
            drive.len() == 1 && drive.chars().all(|c| c.is_ascii_alphabetic())
        }
        _ => false,
    }
}

/// 从 `/proc/mounts` 文本里取出 drvfs 挂载点。
pub fn parse_drvfs_mounts(mounts: &str) -> Vec<PathBuf> {
    mounts
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let _source = fields.next()?;
            let mount_point = fields.next()?;
            let fs_type = fields.next()?;
            let options = fields.next().unwrap_or("");
            let drvfs = fs_type == "drvfs"
                || (fs_type == "9p" && options.split([',', ';']).any(|o| o == "aname=drvfs"));
            drvfs.then(|| PathBuf::from(unescape_mount_field(mount_point)))
        })
        .collect()
}

/// `/proc/mounts` 把空格等字符写成 `\040` 这样的三位八进制转义。
fn unescape_mount_field(field: &str) -> String {
    let bytes = field.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            let escaped = bytes
                .get(i + 1..i + 4)
                .filter(|digits| digits.iter().all(|d| (b'0'..=b'7').contains(d)))
                .and_then(|digits| std::str::from_utf8(digits).ok())
                .and_then(|digits| u8::from_str_radix(digits, 8).ok());
            if let Some(value) = escaped {
                out.push(value);
                i += 4;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// [`Database::open_follower_with`] 的参数。
#[derive(Debug, Clone)]
pub struct FollowerOptions {
    pub window: RangeInclusive<i64>,
    pub when_older: WhenOlder,
    pub platform: HostPlatform,
}

impl FollowerOptions {
    /// 库旧于窗口时拒绝，平台自动探测。
    pub fn new(window: RangeInclusive<i64>) -> Self {
        Self {
            window,
            when_older: WhenOlder::Reject,
            platform: HostPlatform::detect(),
        }
    }
}

/// follower 打开的结果。
pub struct FollowerDatabase {
    pub database: Database,
    /// 打开时读到的 schema 版本（`schema_migrations` 不存在时为 0）。
    pub schema_version: i64,
    pub window: RangeInclusive<i64>,
    pub access: FollowerAccess,
}

impl FollowerDatabase {
    pub fn position(&self) -> SchemaPosition {
        SchemaPosition::classify(self.schema_version, &self.window)
    }

    pub fn is_read_only(&self) -> bool {
        matches!(self.access, FollowerAccess::ReadOnly(_))
    }
}

/// follower 连接当前的版本与权限（[`Database::refresh_follower`] 会更新它）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FollowerStatus {
    pub schema_version: i64,
    pub min: i64,
    pub max: i64,
    pub access: FollowerAccess,
}

impl FollowerStatus {
    pub fn is_read_only(&self) -> bool {
        matches!(self.access, FollowerAccess::ReadOnly(_))
    }
}

/// follower 打不开的原因。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FollowerOpenError {
    /// 窗口为空（min > max）。
    InvalidWindow { window: RangeInclusive<i64> },
    /// WSL 下库文件在 drvfs 上。
    OnDrvfs { path: PathBuf },
    /// 库文件不存在。follower 不建库：建库和迁移都归桌面。
    Missing { path: PathBuf },
    /// 主库文件是 0 字节。SQLite 读这种库时会删掉旁边的 `-wal`（只读连接也会），
    /// 所以在探测之前就拒绝，WAL 原样留给桌面恢复。
    EmptyMainFile { path: PathBuf },
    /// 库比窗口下限旧，且调用方要求拒绝。
    SchemaTooOld {
        found: i64,
        window: RangeInclusive<i64>,
    },
    /// 库在窗口内但不是 WAL。follower 不改 `journal_mode`（那是写库），
    /// 也不在非 WAL 库上读写打开；WAL 由桌面的 `Database::new` 设置。
    NotWal { path: PathBuf, journal_mode: String },
    /// SQLite 层面的失败（打不开、pragma 失败、读不了版本）。
    Sqlite { path: PathBuf, message: String },
}

impl FollowerOpenError {
    /// 与 [`AppError`] 对齐的错误码。
    pub fn code(&self) -> &'static str {
        match self {
            Self::InvalidWindow { .. } => "DB_FOLLOWER_INVALID_WINDOW",
            Self::OnDrvfs { .. } => "DB_FOLLOWER_ON_DRVFS",
            Self::Missing { .. } => "DB_FOLLOWER_MISSING",
            Self::EmptyMainFile { .. } => "DB_FOLLOWER_EMPTY_MAIN",
            Self::SchemaTooOld { .. } => "DB_SCHEMA_TOO_OLD",
            Self::NotWal { .. } => "DB_FOLLOWER_NOT_WAL",
            Self::Sqlite { .. } => "DB_FOLLOWER_OPEN_FAILED",
        }
    }
}

impl std::fmt::Display for FollowerOpenError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidWindow { window } => write!(
                f,
                "invalid follower schema window v{}..=v{}",
                window.start(),
                window.end()
            ),
            Self::OnDrvfs { path } => write!(
                f,
                "refusing to open WAL database on WSL drvfs: {}",
                path.display()
            ),
            Self::Missing { path } => write!(
                f,
                "database does not exist (followers never create it): {}",
                path.display()
            ),
            Self::EmptyMainFile { path } => write!(
                f,
                "database main file is empty (a -wal next to it would be discarded); \
                 start the desktop app to recover it: {}",
                path.display()
            ),
            Self::SchemaTooOld { found, window } => write!(
                f,
                "database schema v{found} is older than the supported window v{}..=v{}; \
                 start the desktop app to upgrade it",
                window.start(),
                window.end()
            ),
            Self::NotWal { path, journal_mode } => write!(
                f,
                "database {} uses journal_mode={journal_mode}, not WAL; followers never change it \
                 (start the desktop app once to initialise it)",
                path.display()
            ),
            Self::Sqlite { path, message } => {
                write!(
                    f,
                    "failed to open {} as follower: {message}",
                    path.display()
                )
            }
        }
    }
}

impl std::error::Error for FollowerOpenError {}

impl From<FollowerOpenError> for AppError {
    fn from(error: FollowerOpenError) -> Self {
        let mut params = HashMap::new();
        match &error {
            FollowerOpenError::InvalidWindow { window }
            | FollowerOpenError::SchemaTooOld { window, .. } => {
                params.insert("min".to_string(), window.start().to_string());
                params.insert("max".to_string(), window.end().to_string());
            }
            FollowerOpenError::OnDrvfs { path }
            | FollowerOpenError::Missing { path }
            | FollowerOpenError::EmptyMainFile { path }
            | FollowerOpenError::NotWal { path, .. }
            | FollowerOpenError::Sqlite { path, .. } => {
                params.insert("path".to_string(), path.display().to_string());
            }
        }
        if let FollowerOpenError::SchemaTooOld { found, .. } = &error {
            params.insert("found".to_string(), found.to_string());
        }
        AppError::coded_with_params(error.code(), error.to_string(), params)
    }
}

/// 版本 + 策略 → 权限。
fn decide_access(
    version: i64,
    window: &RangeInclusive<i64>,
    when_older: WhenOlder,
) -> Option<FollowerAccess> {
    match SchemaPosition::classify(version, window) {
        SchemaPosition::InWindow => Some(FollowerAccess::ReadWrite),
        SchemaPosition::Newer => Some(FollowerAccess::ReadOnly(ReadOnlyReason::SchemaNewer)),
        SchemaPosition::Older => match when_older {
            WhenOlder::Reject => None,
            WhenOlder::ReadOnly => Some(FollowerAccess::ReadOnly(ReadOnlyReason::SchemaOlder)),
        },
    }
}

impl Database {
    /// 以 follower 身份打开 data.db：不跑迁移、不写 `schema_migrations`，
    /// 库旧于 `window` 时返回 [`FollowerOpenError::SchemaTooOld`]，新于 `window` 时只读打开。
    /// 平台（WSL / drvfs）自动探测。
    pub fn open_follower(
        db_path: &Path,
        window: RangeInclusive<i64>,
    ) -> Result<FollowerDatabase, FollowerOpenError> {
        Self::open_follower_with(db_path, FollowerOptions::new(window))
    }

    /// [`Database::open_follower`] 的完整版：可指定「库旧于窗口」的处理方式和平台探测结果。
    ///
    /// 先用 `SQLITE_OPEN_READ_ONLY` 连接探测版本和 `journal_mode`，探测本身不写库；
    /// 窗口外直接留用这条只读连接；窗口内且是 WAL 才另开读写连接（不改 `journal_mode`）。
    pub fn open_follower_with(
        db_path: &Path,
        options: FollowerOptions,
    ) -> Result<FollowerDatabase, FollowerOpenError> {
        let FollowerOptions {
            window,
            when_older,
            platform,
        } = options;
        if window.is_empty() {
            return Err(FollowerOpenError::InvalidWindow { window });
        }
        if platform.is_on_drvfs(db_path) {
            return Err(FollowerOpenError::OnDrvfs {
                path: db_path.to_path_buf(),
            });
        }
        if !db_path.is_file() {
            return Err(FollowerOpenError::Missing {
                path: db_path.to_path_buf(),
            });
        }
        if std::fs::metadata(db_path).is_ok_and(|meta| meta.len() == 0) {
            return Err(FollowerOpenError::EmptyMainFile {
                path: db_path.to_path_buf(),
            });
        }
        let sqlite_err = |message: String| FollowerOpenError::Sqlite {
            path: db_path.to_path_buf(),
            message,
        };

        let probe = conn::open_read_only(db_path).map_err(sqlite_err)?;
        let schema_version = read_schema_version(&probe).map_err(|e| sqlite_err(e.to_string()))?;
        let journal_mode = conn::journal_mode(&probe).map_err(sqlite_err)?;
        let Some(access) = decide_access(schema_version, &window, when_older) else {
            return Err(FollowerOpenError::SchemaTooOld {
                found: schema_version,
                window,
            });
        };
        let connection = match access {
            FollowerAccess::ReadOnly(_) => probe,
            FollowerAccess::ReadWrite => {
                drop(probe);
                if journal_mode != "wal" {
                    return Err(FollowerOpenError::NotWal {
                        path: db_path.to_path_buf(),
                        journal_mode,
                    });
                }
                conn::open_read_write(db_path).map_err(sqlite_err)?
            }
        };
        let access = effective_access(&connection, access).map_err(sqlite_err)?;
        log_open(db_path, schema_version, &window, access);

        let status = FollowerStatus {
            schema_version,
            min: *window.start(),
            max: *window.end(),
            access,
        };
        Ok(FollowerDatabase {
            database: Database {
                conn: Mutex::new(connection),
                follower: Some(FollowerState {
                    path: db_path.to_path_buf(),
                    window: window.clone(),
                    status: Mutex::new(status),
                    generation: std::sync::atomic::AtomicU64::new(0),
                }),
            },
            schema_version,
            window,
            access,
        })
    }

    /// 读当前 schema 版本，不建 `schema_migrations`（表不存在时为 0）。
    /// route B 的宿主在每次申请租约前用它和 [`SchemaPosition::classify`] 重查窗口。
    pub fn read_schema_version(&self) -> Result<i64, AppError> {
        let Some(state) = self.follower.as_ref() else {
            return read_schema_version(&*self.connection()?);
        };
        let _reentry = handle::ReentryGuard::enter(self).ok_or(FollowerWriteError::Reentrant)?;
        let conn = write::lock_follower(self, state)?;
        read_schema_version(&conn)
    }

    /// follower 最近一次确认的版本与权限；非 follower 返回 `None`。
    pub fn follower_status(&self) -> Option<FollowerStatus> {
        let state = self.follower.as_ref()?;
        Some(*state.status.lock().unwrap_or_else(|p| p.into_inner()))
    }

    /// 重新读版本并按窗口升降级（只读 ↔ 读写按**句柄的实际状态**切换）：
    /// - 桌面把旧库迁进窗口：换成读写句柄（要求库是 WAL，否则保持只读）；
    /// - 桌面迁出窗口：换成只读句柄。
    ///
    /// 失败时**不**沿用旧状态：缓存的权限改成 `ReadOnly(VerificationFailed)` 并返回错误，
    /// 调用方必须按不可写处理。非 follower 返回 `Ok(None)`。
    ///
    /// 这只是为了让状态及时；真正的写入边界在 [`Database::follower_write_tx`] 的事务里。
    pub fn refresh_follower(&self) -> Result<Option<FollowerStatus>, AppError> {
        let Some(state) = self.follower.as_ref() else {
            return Ok(None);
        };
        let _reentry = handle::ReentryGuard::enter(self).ok_or(FollowerWriteError::Reentrant)?;
        // 锁中毒（之前有回调 panic）：`lock_follower` 标 `VerificationFailed` 并报 `Poisoned`。
        let mut connection = write::lock_follower(self, state)?;
        let mut status = state.status.lock().unwrap_or_else(|p| p.into_inner());
        match refresh_connection(state, &mut connection) {
            Ok((version, access)) => {
                if access != status.access {
                    log_open(&state.path, version, &state.window, access);
                }
                *status = FollowerStatus {
                    schema_version: version,
                    access,
                    ..*status
                };
                Ok(Some(*status))
            }
            Err(error) => {
                warn!(err = %error, "Follower schema re-check failed; treating it as not writable");
                status.access = FollowerAccess::ReadOnly(ReadOnlyReason::VerificationFailed);
                Err(error)
            }
        }
    }
}

/// 打开 / 换句柄之后核对：SQLite 静默退回只读时，报只读而不是读写。
fn effective_access(
    connection: &Connection,
    wanted: FollowerAccess,
) -> Result<FollowerAccess, String> {
    if wanted == FollowerAccess::ReadWrite && conn::is_read_only_handle(connection)? {
        return Ok(FollowerAccess::ReadOnly(ReadOnlyReason::FileNotWritable));
    }
    Ok(wanted)
}

/// 重读版本，按需换句柄，返回 (版本, 实际权限)。
fn refresh_connection(
    state: &FollowerState,
    connection: &mut Connection,
) -> Result<(i64, FollowerAccess), AppError> {
    let version = read_schema_version(connection)?;
    let target = decide_access(version, &state.window, WhenOlder::ReadOnly)
        .unwrap_or(FollowerAccess::ReadOnly(ReadOnlyReason::SchemaOlder));
    let have_writable = !conn::is_read_only_handle(connection).map_err(AppError::from)?;
    match target {
        FollowerAccess::ReadWrite if !have_writable => {
            let journal_mode = conn::journal_mode(connection).map_err(AppError::from)?;
            if journal_mode != "wal" {
                warn!(
                    journal_mode,
                    "Follower stays read-only: database is not in WAL mode"
                );
                return Ok((version, FollowerAccess::ReadOnly(ReadOnlyReason::NotWal)));
            }
            *connection = conn::open_read_write(&state.path).map_err(AppError::from)?;
            state.next_generation();
        }
        FollowerAccess::ReadOnly(_) if have_writable => {
            *connection = conn::open_read_only(&state.path).map_err(AppError::from)?;
            state.next_generation();
        }
        _ => {}
    }
    // 不论是否换了句柄都重新确认 `query_only`：`CommittedButCleanupFailed` 之后留着的
    // 句柄可能还是 `query_only = OFF`（Codex 第四轮）。
    conn::assert_query_only(connection).map_err(AppError::from)?;
    let access = effective_access(connection, target).map_err(AppError::from)?;
    Ok((version, access))
}

/// follower 的运行时状态（`Database::follower`）。
pub(super) struct FollowerState {
    path: PathBuf,
    window: RangeInclusive<i64>,
    status: Mutex<FollowerStatus>,
    /// 连接世代：`refresh_follower` 每换一次句柄加一（在连接锁里换、在连接锁里读）。
    /// 新连接的 `total_changes` / `data_version` 从头数，分页快照的版本号要带上它才不会撞
    /// （Codex S8b-R 第一轮第 5 条）。
    generation: std::sync::atomic::AtomicU64,
}

impl FollowerState {
    fn next_generation(&self) {
        self.generation
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }

    /// 当前连接世代；调用方必须持有连接锁（换句柄也在连接锁里）。
    pub(super) fn generation(&self) -> u64 {
        self.generation.load(std::sync::atomic::Ordering::SeqCst)
    }
}

fn log_open(
    path: &Path,
    schema_version: i64,
    window: &RangeInclusive<i64>,
    access: FollowerAccess,
) {
    match access {
        FollowerAccess::ReadWrite => info!(
            path = %path.display(),
            schema_version,
            "Database follower is read-write (no migrations; writes only via follower_write_tx)"
        ),
        FollowerAccess::ReadOnly(reason) => warn!(
            path = %path.display(),
            schema_version,
            min = *window.start(),
            max = *window.end(),
            ?reason,
            "Database follower is READ-ONLY: schema outside the supported window"
        ),
    }
}

/// 只读：不建表，`schema_migrations` 不存在时返回 0。
fn read_schema_version(conn: &Connection) -> Result<i64, AppError> {
    let has_table: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'schema_migrations')",
            [],
            |row| row.get(0),
        )
        .map_err(|e| AppError::from(format!("Failed to inspect schema: {e}")))?;
    if !has_table {
        return Ok(0);
    }
    conn.query_row(
        "SELECT COALESCE(MAX(version), 0) FROM schema_migrations",
        [],
        |row| row.get(0),
    )
    .map_err(|e| AppError::from(format!("Failed to query schema version: {e}")))
}

#[path = "db_follower_conn.rs"]
mod conn;
#[path = "db_follower_write.rs"]
mod write;
#[cfg(test)]
pub(crate) use write::fail_restore_once;
pub use write::FollowerWriteError;
#[path = "db_follower_handle.rs"]
mod handle;
pub(crate) use handle::{gate_error, HeldStatement};
pub use handle::{FollowerReader, FollowerTx};
#[path = "db_follower_sql.rs"]
mod sql;

#[cfg(test)]
#[path = "db_follower_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "db_follower_guard_tests.rs"]
mod guard_tests;
#[cfg(test)]
#[path = "db_follower_io_tests.rs"]
mod io_tests;
