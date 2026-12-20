use crate::models::WslDistro;
use crate::repository::UsageStatsRepository;
use crate::services::{LaunchHistoryService, ProviderService};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

mod attribution;
mod background;
mod context;
mod context_window;
mod file_meta;
mod input;
mod query;
mod scan;
mod scan_copies;
mod scan_roots;
mod session_cost;
mod session_files;

use context::ContextFileCache;
use input::UsageKey;
use session_cost::SessionCostEntry;

// 对外接口。
pub use context_window::DEFAULT_CLAUDE_CONTEXT_TOKENS;
pub use input::count_input_chars;

pub struct UsageStatsService {
    repo: Arc<UsageStatsRepository>,
    launch_history: Arc<LaunchHistoryService>,
    provider_service: Option<Arc<ProviderService>>,
    pending_inputs: Mutex<HashMap<UsageKey, u64>>,
    wsl_distros: Mutex<Vec<WslDistro>>,
    background_started: AtomicBool,
    scan_running: AtomicBool,
    context_file_cache: Mutex<HashMap<String, ContextFileCache>>,
    context_reads: Mutex<HashSet<String>>,
    session_costs: Mutex<HashMap<String, SessionCostEntry>>,
    session_cost_reads: Mutex<HashSet<String>>,
    /// 已经告警过"解析失败"的文件。同一个坏文件每轮扫描都会再失败一次，
    /// 每次都 WARN 会把应用日志刷满（实机一天几千条），之后降为 debug。
    scan_failure_warned: Mutex<HashSet<PathBuf>>,
    /// 供 WSL 扫描开关读取；None（测试等场景）视为未禁用
    settings: Option<Arc<crate::services::SettingsService>>,
    native_scan_home: Option<PathBuf>,
    allow_wsl_scan: bool,
    use_scan_environment_overrides: bool,
    /// 后台 flush / 扫描每个周期写库前问一次（docs/123 S2b）；桌面不设置，恒放行。
    background_write_gate: crate::services::BackgroundWriteGate,
    /// 应用数据目录：Claude 额度交接文件在它下面（issue #62）。没设时不读 Claude 额度。
    data_dir: std::sync::OnceLock<PathBuf>,
}

impl UsageStatsService {
    pub fn new(repo: Arc<UsageStatsRepository>, launch_history: Arc<LaunchHistoryService>) -> Self {
        Self::new_internal(
            repo,
            launch_history,
            None,
            None,
            dirs::home_dir(),
            true,
            true,
        )
    }

    pub fn new_with_provider(
        repo: Arc<UsageStatsRepository>,
        launch_history: Arc<LaunchHistoryService>,
        provider_service: Arc<ProviderService>,
    ) -> Self {
        Self::new_internal(
            repo,
            launch_history,
            Some(provider_service),
            None,
            dirs::home_dir(),
            true,
            true,
        )
    }

    fn new_internal(
        repo: Arc<UsageStatsRepository>,
        launch_history: Arc<LaunchHistoryService>,
        provider_service: Option<Arc<ProviderService>>,
        settings: Option<Arc<crate::services::SettingsService>>,
        native_scan_home: Option<PathBuf>,
        allow_wsl_scan: bool,
        use_scan_environment_overrides: bool,
    ) -> Self {
        Self {
            repo,
            launch_history,
            provider_service,
            pending_inputs: Mutex::new(HashMap::new()),
            wsl_distros: Mutex::new(Vec::new()),
            background_started: AtomicBool::new(false),
            scan_running: AtomicBool::new(false),
            context_file_cache: Mutex::new(HashMap::new()),
            context_reads: Mutex::new(HashSet::new()),
            session_costs: Mutex::new(HashMap::new()),
            session_cost_reads: Mutex::new(HashSet::new()),
            scan_failure_warned: Mutex::new(HashSet::new()),
            background_write_gate: Default::default(),
            data_dir: std::sync::OnceLock::new(),
            settings,
            native_scan_home,
            allow_wsl_scan,
            use_scan_environment_overrides,
        }
    }

    pub fn new_with_settings(
        repo: Arc<UsageStatsRepository>,
        launch_history: Arc<LaunchHistoryService>,
        settings: Arc<crate::services::SettingsService>,
    ) -> Self {
        Self::new_internal(
            repo,
            launch_history,
            None,
            Some(settings),
            dirs::home_dir(),
            true,
            true,
        )
    }

    pub fn new_with_provider_and_settings(
        repo: Arc<UsageStatsRepository>,
        launch_history: Arc<LaunchHistoryService>,
        provider_service: Arc<ProviderService>,
        settings: Arc<crate::services::SettingsService>,
    ) -> Self {
        Self::new_internal(
            repo,
            launch_history,
            Some(provider_service),
            Some(settings),
            dirs::home_dir(),
            true,
            true,
        )
    }

    /// Build a deterministic scanner that never reads the process user's real
    /// CLI caches or discovers WSL distributions.
    pub fn new_with_isolated_scan_home(
        repo: Arc<UsageStatsRepository>,
        launch_history: Arc<LaunchHistoryService>,
        native_scan_home: PathBuf,
    ) -> Self {
        Self::new_internal(
            repo,
            launch_history,
            None,
            None,
            Some(native_scan_home),
            false,
            false,
        )
    }

    /// WSL 扫描是否被设置禁用
    fn wsl_scan_disabled(&self) -> bool {
        self.settings
            .as_ref()
            .is_some_and(|settings| settings.get_settings().general.disable_wsl_usage_scan)
    }

    /// WSL 扫描门控：设置未禁用 且 WSL VM 本来就在运行。
    /// 探测零副作用（只查 vmmem 进程），保证"单纯启动 app 绝不唤醒 WSL"。
    fn wsl_scan_allowed(&self) -> bool {
        self.allow_wsl_scan
            && !self.wsl_scan_disabled()
            && crate::services::wsl_discovery_service::is_wsl_vm_running()
    }

    fn extra_account_dirs(&self) -> crate::models::settings::AccountDirSettings {
        self.settings
            .as_ref()
            .map(|settings| settings.get_settings().account_dirs)
            .unwrap_or_default()
    }
}

#[cfg(test)]
#[path = "usage_stats_service_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "usage_background_tests.rs"]
mod background_tests;

#[cfg(test)]
#[path = "usage_activity_scan_tests.rs"]
mod activity_scan_tests;

#[cfg(test)]
#[path = "usage_stats_flush_tests.rs"]
mod flush_tests;

#[cfg(test)]
#[path = "usage_store_contract_tests.rs"]
mod store_contract_tests;

#[cfg(test)]
#[path = "usage_claude_copies_tests.rs"]
mod claude_copies_tests;

#[cfg(test)]
#[path = "usage_codex_home_tests.rs"]
mod codex_home_tests;
