//! 进程级的「登录账号目录来源」：给无状态的会话读取函数（`claude_session_service` /
//! `codex_session_service`）用，让它们在默认目录之外也扫到各登录账号的目录。
//!
//! 只记一个对 `ProviderService` 的弱引用；没注册（测试、CLI 工具）时就只扫默认目录。
//! 会话历史本身仍按账号隔离存放——这里只是**读**时把各账号的目录一起列出来。

use super::{login_account_dirs, LoginAccountDir};
use crate::services::ProviderService;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock, Weak};

fn slot() -> &'static Mutex<Option<Weak<ProviderService>>> {
    static SLOT: OnceLock<Mutex<Option<Weak<ProviderService>>>> = OnceLock::new();
    SLOT.get_or_init(|| Mutex::new(None))
}

/// 注册账号目录来源（应用启动时调用一次；重复调用以最后一次为准）。
pub fn register_account_root_source(providers: &Arc<ProviderService>) {
    let mut guard = slot().lock().unwrap_or_else(|e| e.into_inner());
    *guard = Some(Arc::downgrade(providers));
}

/// 全部登录账号的目录。没注册来源、来源已释放时返回空。
pub fn registered_account_dirs() -> Vec<LoginAccountDir> {
    let providers = slot()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .and_then(Weak::upgrade);
    providers
        .map(|providers| login_account_dirs(&providers.list_providers()))
        .unwrap_or_default()
}

/// 一个会话转录扫描根：默认目录（不带账号）或某个登录账号的目录。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionScanRoot {
    /// 转录目录（Claude 的 `projects`、Codex 的 `sessions`）。
    pub dir: PathBuf,
    /// 所属登录账号；默认目录为 `None`。
    pub account_id: Option<String>,
    pub account_name: Option<String>,
}
