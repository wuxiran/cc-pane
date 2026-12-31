//! 会话目录规则的公共部分：环境、用途、去重。每个 CLI 的具体目录在它自己的文件里。
//!
//! 同一个 CLI 的根按用途取不同的子集，差别只写在 store 的 `roots` 里：
//!
//! | 用途 | 取哪些 |
//! | --- | --- |
//! | [`RootPurpose::Lookup`] 按会话 id 找文件 | 所有可能的位置（id 精确匹配，多找不会认错） |
//! | [`RootPurpose::Index`] 会话索引 | 所有现行位置 |
//! | [`RootPurpose::List`] 列历史、迁移会话 | 当前生效的默认目录 + 登录账号目录 |
//! | [`RootPurpose::Usage`] 用量统计 | 主目录下的默认目录 + 登录账号目录（+ Claude 的额外账号目录、Codex 的 `CODEX_HOME` 与旧隔离目录） |

use super::CliSessionStore;
use crate::models::provider::Provider;
use crate::models::settings::AccountDirSettings;
use crate::services::account_dirs;
use crate::services::login_account::{
    login_account_dirs, registered_account_dirs, LoginAccountDir, SessionScanRoot,
};
use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// 会影响会话位置的环境变量。
const DIR_ENV_VARS: [&str; 6] = [
    "CLAUDE_CONFIG_DIR",
    "CODEX_HOME",
    "GROK_HOME",
    "OPENCODE_DATA_DIR",
    "OPENCODE_DB",
    "XDG_DATA_HOME",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RootPurpose {
    Lookup,
    Index,
    List,
    Usage,
}

/// 算目录要用到的外部状态。测试直接构造，不读进程环境和真实主目录。
#[derive(Debug, Clone, Default)]
pub(crate) struct RootContext {
    home: Option<PathBuf>,
    env: HashMap<&'static str, OsString>,
    provider_config_dir: Option<PathBuf>,
    accounts: Vec<LoginAccountDir>,
    extra_account_dirs: AccountDirSettings,
    /// hook 学到的会话根：CLI id 与目录。只用于按会话 id 读记录，不进 [`session_roots`]。
    learned_roots: Vec<(String, String)>,
}

impl RootContext {
    /// 只看给定主目录，不看环境变量（WSL 主目录、隔离扫描、测试）。
    pub fn for_home(home: &Path) -> Self {
        Self {
            home: Some(home.to_path_buf()),
            ..Self::default()
        }
    }

    /// 当前进程的主目录与环境变量，不含登录账号。
    pub fn from_process() -> Self {
        Self {
            home: dirs::home_dir(),
            ..Self::default()
        }
        .with_process_env()
    }

    pub fn with_process_env(self) -> Self {
        DIR_ENV_VARS
            .iter()
            .fold(self, |ctx, name| match std::env::var_os(name) {
                Some(value) => ctx.with_env(name, value),
                None => ctx,
            })
    }

    /// 同上，加上应用启动时注册的登录账号与额外账号目录（给拿不到这两个服务的调用方）。
    pub fn from_process_with_accounts() -> Self {
        Self {
            accounts: registered_account_dirs(),
            extra_account_dirs: account_dirs::registered_settings(),
            ..Self::from_process()
        }
    }

    pub fn with_env(mut self, name: &'static str, value: impl Into<OsString>) -> Self {
        self.env.insert(name, value.into());
        self
    }

    /// 启动时选的供应商自带的配置目录。
    pub fn with_provider_config_dir(mut self, dir: Option<PathBuf>) -> Self {
        self.provider_config_dir = dir;
        self
    }

    pub fn with_providers(mut self, providers: &[Provider]) -> Self {
        self.accounts = login_account_dirs(providers);
        self
    }

    pub fn with_learned_roots(mut self, roots: Vec<(String, String)>) -> Self {
        self.learned_roots = roots;
        self
    }

    /// 用户在设置里配的额外账号目录。只属于本机主目录，WSL 主目录不要带。
    pub fn with_extra_account_dirs(mut self, settings: AccountDirSettings) -> Self {
        self.extra_account_dirs = settings;
        self
    }

    /// 某个 CLI 现在存在的额外账号目录（配置目录，不是会话根）。
    pub fn extra_account_dirs(&self, cli_tool: &str) -> Vec<PathBuf> {
        self.home()
            .map(|home| account_dirs::existing_dirs(&self.extra_account_dirs, cli_tool, home))
            .unwrap_or_default()
    }

    pub fn home(&self) -> Option<&Path> {
        self.home.as_deref()
    }

    /// 设了但为空等于没设。
    pub fn env_dir(&self, name: &str) -> Option<PathBuf> {
        self.env
            .get(name)
            .filter(|value| !value.to_string_lossy().trim().is_empty())
            .map(PathBuf::from)
    }

    pub fn provider_config_dir(&self) -> Option<&Path> {
        self.provider_config_dir.as_deref()
    }

    pub(super) fn home_roots(
        &self,
        roots_of: impl Fn(&Path) -> Vec<PathBuf>,
    ) -> Vec<SessionScanRoot> {
        plain(self.home().map(roots_of).unwrap_or_default())
    }

    /// 登录账号目录里已经存在的会话根，带账号归属。
    pub(super) fn account_roots(
        &self,
        cli_tool: &str,
        roots_of: impl Fn(&Path) -> Vec<PathBuf>,
    ) -> Vec<SessionScanRoot> {
        self.accounts
            .iter()
            .filter(|account| account.cli_tool == cli_tool)
            .flat_map(|account| {
                roots_of(&account.dir)
                    .into_iter()
                    .filter(|dir| dir.is_dir())
                    .map(|dir| SessionScanRoot {
                        dir,
                        account_id: Some(account.account_id.clone()),
                        account_name: Some(account.account_name.clone()),
                    })
            })
            .collect()
    }
}

/// 不属于任何登录账号的根。
pub(super) fn plain(dirs: impl IntoIterator<Item = PathBuf>) -> Vec<SessionScanRoot> {
    dirs.into_iter()
        .map(|dir| SessionScanRoot {
            dir,
            account_id: None,
            account_name: None,
        })
        .collect()
}

/// 两个路径是不是同一个目录（解析软链接；目录不存在时只比较字面路径）。
pub(crate) fn same_dir(a: &Path, b: &Path) -> bool {
    a == b || matches!((a.canonicalize(), b.canonicalize()), (Ok(a), Ok(b)) if a == b)
}

/// 在一个 CLI 的全部会话根里按 `find` 找记录，含 hook 学到的目录；切换账号会把记录复制到
/// 别的目录，同一会话有几份时取最近写过的。
pub(super) fn newest_session_file(
    store: &dyn CliSessionStore,
    ctx: &RootContext,
    find: impl Fn(&Path) -> Option<PathBuf>,
) -> Option<PathBuf> {
    let known = session_roots(store, ctx, RootPurpose::Lookup)
        .into_iter()
        .map(|root| root.dir);
    let learned = ctx
        .learned_roots
        .iter()
        .filter(|(cli_tool, _)| cli_tool == store.id())
        .map(|(_, dir)| PathBuf::from(dir));
    let modified = |path: &PathBuf| std::fs::metadata(path).and_then(|m| m.modified()).ok();
    known
        .chain(learned)
        .filter_map(|root| find(&root))
        .map(|path| (modified(&path), path))
        // 时间相同取先出现的：max_by_key 取最后一个，所以反过来用 reduce
        .reduce(|best, next| if next.0 > best.0 { next } else { best })
        .map(|(_, path)| path)
}

/// 取一个 CLI 的会话根。同一目录只出现一次，先出现的为准。
pub(crate) fn session_roots(
    store: &dyn CliSessionStore,
    ctx: &RootContext,
    purpose: RootPurpose,
) -> Vec<SessionScanRoot> {
    let mut seen = std::collections::HashSet::new();
    store
        .roots(ctx, purpose)
        .into_iter()
        .filter(|root| {
            // 用量按文件路径落库：同一目录的两种写法一旦都统计过，中途改成合并会让其中一份
            // 停在旧数字上。所以用量只按字面路径去重，数字与之前一致。
            let key = match purpose {
                RootPurpose::Usage => root.dir.clone(),
                _ => std::fs::canonicalize(&root.dir).unwrap_or_else(|_| root.dir.clone()),
            };
            seen.insert(key)
        })
        .collect()
}

/// 列历史用的根（当前进程环境 + 已注册的登录账号）。
pub(crate) fn listed_roots(cli_tool: &str) -> Vec<SessionScanRoot> {
    super::store(cli_tool)
        .map(|store| {
            session_roots(
                store,
                &RootContext::from_process_with_accounts(),
                RootPurpose::List,
            )
        })
        .unwrap_or_default()
}
