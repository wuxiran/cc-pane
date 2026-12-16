#[cfg(test)]
use crate::models::UsageEntry;
use crate::models::{
    ContextUsageSnapshot, ContextUsageStatus, SessionCostSnapshot, SessionUsageScan,
    UsageActivityResult, UsageDayPoint, UsageModelDelta, UsageQueryResult, UsageSessionRecord,
    UsageStatsDelta, UsageTotals, WslDistro, WslDistroState,
};
use crate::repository::UsageStatsRepository;
use crate::services::cli_sessions::{
    collect_jsonl_files_limited, session_roots, store, stores, ContextObservation, ContextReader,
    CostReader, RootContext, RootPurpose, SessionCopies, UsageScanner,
};
use crate::services::session_cost::{CostLedger, PRICING_AS_OF};
use crate::services::usage_activity;
use crate::services::{LaunchHistoryService, ProviderService};
use crate::utils::{error::AppError, AppResult};
use anyhow::{anyhow, Context, Result};
use chrono::{Duration as ChronoDuration, Local};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tokio::time::{sleep, Duration};
use tracing::{debug, error, info, warn};

const GLOBAL_WORKSPACE: &str = "_global";
const UNKNOWN_CLI: &str = "unknown";
const USAGE_SCAN_INTERVAL_SECS: u64 = 300;
const WSL_DISCOVERY_REFRESH_TICKS: u32 = 10;
/// 统计算法版本。变更（如 Claude message.id 去重）时 +1：
/// 启动检测到版本不一致会清空 scan_state 强制全量重扫，历史聚合行被 REPLACE 重算。
/// v5：新增用户提问数 / 按模型 token / 会话跨度，需要全量回填。
const USAGE_SCAN_ALGO_VERSION: u64 = 5;
/// 版本号伪装成一条 scan_state 记录存储（jsonl_path 用 sentinel，不会与真实路径冲突）
const USAGE_SCAN_ALGO_VERSION_KEY: &str = "_algo_version";
/// 同一会话的其他副本的扫描状态键前缀。
const COPY_STATE_PREFIX: &str = "copy:";
/// 一组副本上次合并时的批次号的键前缀，见 [`UsageStatsService::scan_copies`]。
const COPY_BATCH_PREFIX: &str = "copies:";
const CONTEXT_USAGE_PARSER_VERSION: &str = "context-v1";
const MAX_CONTEXT_SCAN_FILES: usize = 20_000;
const MAX_SESSION_COST_LEDGERS: usize = 64;
/// 兜底上下文窗口大小。Provider DB 三层 lookup 全 miss 时返回这个值，让状态栏
/// `Ctx:` 段显示有效数字而非 `-%` / WINDOW_UNKNOWN。1M 贴近现代大模型上限
/// （Sonnet-4 / Opus-4.5 都是 1M），避免错把真实 1M 模型显示成「200k 半满」。
/// 仅对 claude 生效；codex 仍走 WINDOW_UNKNOWN 因为 `effective = window - 12_000`
/// 没有真实 window 不能硬编。
pub const DEFAULT_CLAUDE_CONTEXT_TOKENS: u64 = 1_000_000;

#[derive(Debug, Clone, Hash, PartialEq, Eq)]
struct UsageKey {
    date: String,
    cli_tool: String,
    workspace_name: String,
}

#[derive(Clone)]
struct ScanRoot {
    scanner: &'static dyn UsageScanner,
    path: PathBuf,
    origin: ScanOrigin,
    twin: Option<Twin>,
}

/// 默认目录与改过位置的目录（`CODEX_HOME`）里，相对路径相同的文件是同一个会话的两份。
/// 只按默认目录里的路径记一次，内容取较长的那份（复制后可能在任一边续写）。
#[derive(Clone)]
enum Twin {
    /// 本目录是默认目录，值为改过位置的目录。
    Relocated(PathBuf),
    /// 本目录改过位置，值为默认目录。
    Default(PathBuf),
}

/// 按天、按模型的聚合与会话记录。
type AggregatedUsage = (
    Vec<UsageStatsDelta>,
    Vec<UsageModelDelta>,
    Option<UsageSessionRecord>,
);

struct ContextRequest {
    record: crate::repository::LaunchRecord,
    pty_session_id: String,
    cli: String,
    context: &'static dyn ContextReader,
    resume_id: String,
}

/// `provider_window_for_request` 的解析结果。`ProviderModel` 命中 Provider DB
/// 时返回，window_source 标 `"provider-model"`；`DefaultFallback` 表示三层全
/// miss 走兜底常量，window_source 标 `"default-fallback:1m"`（或未来其他值）。
/// 区分这两个来源让诊断/排障仍能看出「用户没配」与「配了命中」的差别。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WindowResolution {
    ProviderModel(u64),
    DefaultFallback(u64),
}

impl WindowResolution {
    fn tokens(self) -> u64 {
        match self {
            WindowResolution::ProviderModel(value) | WindowResolution::DefaultFallback(value) => {
                value
            }
        }
    }

    fn source_label(self) -> &'static str {
        match self {
            WindowResolution::ProviderModel(_) => "provider-model",
            // 与 `DEFAULT_CLAUDE_CONTEXT_TOKENS` 保持一致；常量改值时这里同步。
            WindowResolution::DefaultFallback(value) if value == DEFAULT_CLAUDE_CONTEXT_TOKENS => {
                "default-fallback:1m"
            }
            WindowResolution::DefaultFallback(_) => "default-fallback",
        }
    }
}

#[derive(Debug, Clone)]
struct ContextFileCache {
    path: PathBuf,
    resume_id: String,
    file_identity: (u64, u64),
    file_len: u64,
    modified_at_ms: i64,
    byte_offset: u64,
    observation: Option<ContextObservation>,
}

#[derive(Debug)]
struct SessionCostEntry {
    path: PathBuf,
    resume_id: String,
    ledger: CostLedger,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ScanOrigin {
    Native,
    Wsl { distro: String },
}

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

    pub fn start_background_tasks(self: &Arc<Self>) {
        if self
            .background_started
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return;
        }

        let handle = match tokio::runtime::Handle::try_current() {
            Ok(handle) => handle,
            Err(error) => {
                self.background_started.store(false, Ordering::SeqCst);
                warn!(err = %error, "Usage stats background tasks require a Tokio runtime");
                return;
            }
        };

        let flush_service = self.clone();
        handle.spawn(async move {
            loop {
                sleep(Duration::from_secs(30)).await;
                flush_service.clone().flush_cycle().await;
            }
        });

        let scan_service = self.clone();
        handle.spawn(async move {
            // 启动首扫只扫本机：不做 WSL discovery，保证"单纯启动 app 不唤醒 WSL"
            // （issue #37：\\wsl$ 访问与 wsl.exe 调用会拉起/保活 Vmmem VM）。
            scan_service
                .clone()
                .refresh_usage_stats_from_cache_logged()
                .await;
            let mut tick = 0u32;
            loop {
                sleep(Duration::from_secs(USAGE_SCAN_INTERVAL_SECS)).await;
                tick = tick.wrapping_add(1);
                // 缓存为空且 WSL 已在跑时提前 discovery，WSL 用户最多等一个
                // 扫描周期统计就能跟上，不必等满 10 tick。
                let cache_empty = scan_service
                    .wsl_distros
                    .lock()
                    .map(|guard| guard.is_empty())
                    .unwrap_or(false);
                if tick.is_multiple_of(WSL_DISCOVERY_REFRESH_TICKS) || cache_empty {
                    scan_service.refresh_wsl_distros().await;
                }
                scan_service
                    .clone()
                    .refresh_usage_stats_from_cache_logged()
                    .await;
            }
        });
    }

    pub fn record_input(&self, session_id: &str, raw_text: &str) -> AppResult<()> {
        self.record_input_chars(session_id, count_input_chars(raw_text) as u32)
    }

    pub fn record_input_chars(&self, session_id: &str, char_count: u32) -> AppResult<()> {
        if char_count == 0 {
            return Ok(());
        }

        let (cli_tool, workspace_name) = self.resolve_pty_context(session_id);
        let key = UsageKey {
            date: today_string(),
            cli_tool,
            workspace_name,
        };
        let mut pending = self
            .pending_inputs
            .lock()
            .map_err(|_| AppError::from("Usage input accumulator lock poisoned"))?;
        *pending.entry(key).or_insert(0) += u64::from(char_count);
        Ok(())
    }

    /// 后台 flush 的一个周期：门关着（data.db 只读）时跳过，增量留在内存里。
    async fn flush_cycle(self: Arc<Self>) {
        if !self.background_write_gate.allows_writes() {
            debug!("Usage input flush skipped: database writes are paused");
            return;
        }
        match tokio::task::spawn_blocking(move || self.flush_pending()).await {
            Ok(Ok(())) => {}
            Ok(Err(error)) => error!(err = %error, "Failed to flush usage input stats"),
            Err(error) => error!(err = %error, "Usage input flush task failed"),
        }
    }

    /// 后台写库的许可（docs/123 S2b）：flush 和扫描每次写库前取一个，取不到（返回 `None`）
    /// 就跳过这次写——flush 把增量留在内存里，扫描就此停下。桌面不调用，恒放行。
    pub fn set_background_write_gate(
        &self,
        gate: impl Fn() -> Option<crate::services::BackgroundWritePermit> + Send + Sync + 'static,
    ) {
        self.background_write_gate.set(gate);
    }

    /// 把累积的输入增量写库。写失败时，**没写进去的**增量放回累加器（Codex S2 第二轮 #10：
    /// 原来先 `mem::take` 再写，写失败就丢了）；已经写进去的不放回，避免重复计数。
    pub fn flush_pending(&self) -> AppResult<()> {
        let pending = {
            let mut guard = self
                .pending_inputs
                .lock()
                .map_err(|_| AppError::from("Usage input accumulator lock poisoned"))?;
            std::mem::take(&mut *guard)
        };

        let mut remaining = pending.into_iter();
        while let Some((key, char_count)) = remaining.next() {
            let delta = UsageStatsDelta {
                date: key.date.clone(),
                cli_tool: key.cli_tool.clone(),
                workspace_name: key.workspace_name.clone(),
                char_count,
                ..UsageStatsDelta::default()
            };
            let Some(_permit) = self.background_write_gate.try_write() else {
                debug!("Usage input flush paused: database writes are paused");
                self.restore_pending(std::iter::once((key, char_count)).chain(remaining));
                return Ok(());
            };
            if let Err(error) = self.repo.upsert_pty_input(&delta) {
                self.restore_pending(std::iter::once((key, char_count)).chain(remaining));
                return Err(AppError::from(error));
            }
        }
        Ok(())
    }

    fn restore_pending(&self, unsaved: impl Iterator<Item = (UsageKey, u64)>) {
        let mut guard = self
            .pending_inputs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        for (key, char_count) in unsaved {
            *guard.entry(key).or_insert(0) += char_count;
        }
    }

    pub async fn refresh_usage_stats(self: Arc<Self>) -> AppResult<()> {
        self.refresh_wsl_distros().await;
        tokio::task::spawn_blocking(move || self.refresh_usage_stats_from_cache())
            .await
            .map_err(|e| AppError::from(e.to_string()))?
    }

    fn refresh_usage_stats_from_cache(&self) -> AppResult<()> {
        if self
            .scan_running
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return Ok(());
        }

        struct ScanGuard<'a>(&'a AtomicBool);
        impl Drop for ScanGuard<'_> {
            fn drop(&mut self) {
                self.0.store(false, Ordering::SeqCst);
            }
        }
        let _guard = ScanGuard(&self.scan_running);

        if !self.ensure_scan_algo_version() {
            // 算法版本要重置但写库被暂停：按旧的 scan_state 扫会跳过本该重算的文件，整轮停下。
            debug!("Usage scan stopped: algo-version reset deferred, database writes are paused");
            return Ok(());
        }
        self.scan_all_usage_files().map_err(AppError::from)
    }

    pub fn query_usage(
        &self,
        range_days: u32,
        workspace_filter: Option<String>,
    ) -> AppResult<UsageQueryResult> {
        let range_days = range_days.clamp(1, 365);
        let today = Local::now().date_naive();
        let start = today - ChronoDuration::days(i64::from(range_days.saturating_sub(1)));
        let start_date = start.format("%Y-%m-%d").to_string();
        let workspace_filter = workspace_filter
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty());

        let rows = self
            .repo
            .query_rows(&start_date, workspace_filter)
            .map_err(AppError::from)?;
        let mut days = BTreeMap::new();
        for offset in 0..range_days {
            let date = (start + ChronoDuration::days(i64::from(offset)))
                .format("%Y-%m-%d")
                .to_string();
            days.insert(
                date.clone(),
                UsageDayPoint {
                    date,
                    ..UsageDayPoint::default()
                },
            );
        }

        let mut totals = UsageTotals::default();
        let mut by_cli = HashMap::<String, UsageTotals>::new();
        for row in rows {
            totals.char_count += row.totals.char_count;
            totals.token_input += row.totals.token_input;
            totals.token_output += row.totals.token_output;
            totals.token_cache_read += row.totals.token_cache_read;
            totals.token_cache_creation += row.totals.token_cache_creation;
            let cli_totals = by_cli.entry(row.cli_tool.clone()).or_default();
            cli_totals.char_count += row.totals.char_count;
            cli_totals.token_input += row.totals.token_input;
            cli_totals.token_output += row.totals.token_output;
            cli_totals.token_cache_read += row.totals.token_cache_read;
            cli_totals.token_cache_creation += row.totals.token_cache_creation;

            if let Some(day) = days.get_mut(&row.date) {
                apply_row_to_day(day, &row.cli_tool, &row.totals);
            }
        }

        Ok(UsageQueryResult {
            series: days.into_values().collect(),
            totals,
            by_cli,
            workspaces: self.repo.list_workspaces().map_err(AppError::from)?,
        })
    }

    /// 首页活跃度面板：`range_days` 天的每日 token / 提问数（热力图与连续天数），
    /// 最近 `model_days` 天按模型的 token（趋势图），以及区间内的会话统计。
    pub fn query_usage_activity(
        &self,
        range_days: u32,
        model_days: u32,
        workspace_filter: Option<String>,
    ) -> AppResult<UsageActivityResult> {
        let range_days = range_days.clamp(1, 400);
        let model_days = model_days.clamp(1, range_days);
        let today = Local::now().date_naive();
        let start = today - ChronoDuration::days(i64::from(range_days - 1));
        let model_start = today - ChronoDuration::days(i64::from(model_days - 1));
        let start_date = start.format("%Y-%m-%d").to_string();
        let model_start_date = model_start.format("%Y-%m-%d").to_string();
        let workspace_filter = workspace_filter
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty());

        let rows = self
            .repo
            .query_activity_days(&start_date, workspace_filter)
            .map_err(AppError::from)?;
        let models = self
            .repo
            .query_model_days(&model_start_date, workspace_filter)
            .map_err(AppError::from)?;
        let (session_count, longest_session) = self
            .repo
            .query_session_summary(&start_date, workspace_filter)
            .map_err(AppError::from)?;

        Ok(UsageActivityResult {
            days: usage_activity::fill_activity_days(start, range_days, rows),
            models,
            session_count,
            longest_session,
            workspaces: self.repo.list_workspaces().map_err(AppError::from)?,
        })
    }

    /// Resolve and parse the latest context observation for one managed PTY session.
    /// This intentionally does not use the historical usage aggregate.
    pub fn context_usage_for_pty(&self, pty_session_id: &str) -> ContextUsageSnapshot {
        let acquired = self
            .context_reads
            .lock()
            .map(|mut reads| reads.insert(pty_session_id.to_string()))
            .unwrap_or(false);
        if !acquired {
            return ContextUsageSnapshot::error("SOURCE_UNAVAILABLE", now_millis());
        }
        let result = self.context_usage_for_pty_uncached(pty_session_id);
        if let Ok(mut reads) = self.context_reads.lock() {
            reads.remove(pty_session_id);
        }
        result
    }

    fn context_usage_for_pty_uncached(&self, pty_session_id: &str) -> ContextUsageSnapshot {
        let observed_at = now_millis();
        let request = match self.context_request(pty_session_id, observed_at) {
            Ok(request) => request,
            Err(snapshot) => {
                self.invalidate_context_usage(pty_session_id);
                return *snapshot;
            }
        };
        if let Ok(mut cache) = self.context_file_cache.lock() {
            if cache
                .get(pty_session_id)
                .is_some_and(|entry| entry.resume_id != request.resume_id)
            {
                cache.remove(pty_session_id);
            }
        }
        let path = self
            .cached_context_path(&request.pty_session_id, &request.resume_id)
            .filter(|path| path.is_file())
            .or_else(|| find_context_session_file(self, &request));
        let Some(path) = path else {
            self.invalidate_context_usage(pty_session_id);
            // resume id 由创建方预分配，CLI 在首轮对话前不会写 transcript：
            // 文件还没出现是「新会话尚未开始」，不是错误。
            return ContextUsageSnapshot::waiting("WAITING_FIRST_RESPONSE", observed_at);
        };
        let snapshot = self.read_context_snapshot(&request, &path, observed_at);
        // The identity can change while a slow UNC/transcript read is in progress.
        match self.context_request(pty_session_id, observed_at) {
            Ok(current) if current.resume_id == request.resume_id => snapshot,
            _ => {
                self.invalidate_context_usage(pty_session_id);
                ContextUsageSnapshot::waiting("SESSION_IDENTITY_CHANGED", observed_at)
            }
        }
    }

    /// Forget observations on clear/resume. The identity owner must also clear or
    /// update launch_history so a later poll cannot rediscover the old transcript.
    pub fn invalidate_context_usage(&self, pty_session_id: &str) {
        if let Ok(mut cache) = self.context_file_cache.lock() {
            cache.remove(pty_session_id);
        }
        if let Ok(mut costs) = self.session_costs.lock() {
            costs.remove(pty_session_id);
        }
    }

    /// 当前 agent 会话（含子 agent）按公开 API 价估算的累计费用。
    pub fn session_cost_for_pty(&self, pty_session_id: &str) -> SessionCostSnapshot {
        let acquired = self
            .session_cost_reads
            .lock()
            .map(|mut reads| reads.insert(pty_session_id.to_string()))
            .unwrap_or(false);
        if !acquired {
            return empty_session_cost(
                ContextUsageStatus::Error,
                "SOURCE_UNAVAILABLE",
                now_millis(),
            );
        }
        let result = self.session_cost_for_pty_uncached(pty_session_id);
        if let Ok(mut reads) = self.session_cost_reads.lock() {
            reads.remove(pty_session_id);
        }
        result
    }

    fn session_cost_for_pty_uncached(&self, pty_session_id: &str) -> SessionCostSnapshot {
        let observed_at = now_millis();
        let request = match self.context_request(pty_session_id, observed_at) {
            Ok(request) => request,
            Err(snapshot) => {
                self.invalidate_context_usage(pty_session_id);
                return empty_session_cost(
                    snapshot.status,
                    snapshot
                        .diagnostic_code
                        .as_deref()
                        .unwrap_or("SOURCE_UNAVAILABLE"),
                    observed_at,
                );
            }
        };
        let Some(reader) = cost_reader(&request.cli) else {
            return empty_session_cost(
                ContextUsageStatus::Error,
                "RUNTIME_UNSUPPORTED",
                observed_at,
            );
        };
        // 账本取出来处理：读大文件时不持锁，别的会话的轮询不用排队。
        let cached = self
            .session_costs
            .lock()
            .ok()
            .and_then(|mut costs| costs.remove(pty_session_id))
            .filter(|entry| entry.resume_id == request.resume_id && entry.path.is_file());
        let mut entry = match cached {
            Some(entry) => entry,
            None => {
                let Some(path) = find_context_session_file(self, &request) else {
                    // 同上：transcript 尚未落盘 = 新会话还没开始。
                    return empty_session_cost(
                        ContextUsageStatus::Waiting,
                        "WAITING_FIRST_RESPONSE",
                        observed_at,
                    );
                };
                SessionCostEntry {
                    path,
                    resume_id: request.resume_id.clone(),
                    ledger: CostLedger::default(),
                }
            }
        };
        let side_files = reader.side_files(&entry.path);
        if let Err(error) = entry.ledger.refresh(reader, &entry.path, &side_files) {
            warn!(path = %entry.path.display(), err = %error, "Failed to read session cost");
            return empty_session_cost(
                ContextUsageStatus::Error,
                "SOURCE_UNAVAILABLE",
                observed_at,
            );
        }
        let totals = entry.ledger.totals();
        let rate_limits = entry.ledger.rate_limits().cloned();
        // 读文件期间身份可能变了（/clear、resume），旧账不能显示给新会话。
        let unchanged = self
            .context_request(pty_session_id, observed_at)
            .is_ok_and(|current| current.resume_id == request.resume_id);
        if !unchanged {
            return empty_session_cost(
                ContextUsageStatus::Waiting,
                "SESSION_IDENTITY_CHANGED",
                observed_at,
            );
        }
        if let Ok(mut costs) = self.session_costs.lock() {
            if costs.len() >= MAX_SESSION_COST_LEDGERS {
                // 淘汰只是下次轮询重读一遍，不会算错。
                costs.clear();
            }
            costs.insert(pty_session_id.to_string(), entry);
        }
        if totals.calls == 0 {
            let mut snapshot = empty_session_cost(
                ContextUsageStatus::Waiting,
                "WAITING_FIRST_RESPONSE",
                observed_at,
            );
            snapshot.agent_session_id = Some(request.resume_id);
            snapshot.rate_limits = rate_limits;
            return snapshot;
        }
        SessionCostSnapshot {
            status: ContextUsageStatus::Ready,
            cost_usd: totals.cost_usd,
            has_unpriced_usage: totals.has_unpriced_usage,
            input_tokens: totals.input_tokens,
            output_tokens: totals.output_tokens,
            cache_read_tokens: totals.cache_read_tokens,
            cache_write_tokens: totals.cache_write_tokens,
            models: totals.models,
            pricing_as_of: PRICING_AS_OF.to_string(),
            agent_session_id: Some(request.resume_id),
            observed_at,
            diagnostic_code: None,
            rate_limits,
        }
    }

    fn context_request(
        &self,
        pty_session_id: &str,
        observed_at: i64,
    ) -> Result<ContextRequest, Box<ContextUsageSnapshot>> {
        if !valid_context_session_id(pty_session_id) {
            return Err(Box::new(ContextUsageSnapshot::error(
                "SESSION_NOT_FOUND",
                observed_at,
            )));
        }
        let record = match self.launch_history.find_by_pty_session_id(pty_session_id) {
            Ok(Some(record)) => record,
            Ok(None) => {
                return Err(Box::new(ContextUsageSnapshot::error(
                    "SESSION_NOT_FOUND",
                    observed_at,
                )))
            }
            Err(error) => {
                warn!(pty_session_id = %pty_session_id, err = %error, "Failed to resolve context launch history");
                return Err(Box::new(ContextUsageSnapshot::error(
                    "SOURCE_UNAVAILABLE",
                    observed_at,
                )));
            }
        };
        let cli = record.cli_tool.trim().to_ascii_lowercase();
        let Some(context) = store(&cli)
            .and_then(|store| store.context_reader())
            .filter(|_| !record.runtime_kind.eq_ignore_ascii_case("ssh"))
        else {
            return Err(Box::new(ContextUsageSnapshot::error(
                "RUNTIME_UNSUPPORTED",
                observed_at,
            )));
        };
        let Some(resume_id) = record
            .resume_session_id
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty() && *value != "new")
            .map(str::to_owned)
        else {
            return Err(Box::new(ContextUsageSnapshot::waiting(
                "WAITING_FIRST_RESPONSE",
                observed_at,
            )));
        };
        if !valid_context_session_id(&resume_id) {
            return Err(Box::new(ContextUsageSnapshot::error(
                "SESSION_NOT_FOUND",
                observed_at,
            )));
        }
        if record.runtime_kind.eq_ignore_ascii_case("wsl") && !self.wsl_scan_allowed() {
            return Err(Box::new(ContextUsageSnapshot::error(
                "SOURCE_UNAVAILABLE",
                observed_at,
            )));
        }
        Ok(ContextRequest {
            record,
            pty_session_id: pty_session_id.to_string(),
            cli,
            context,
            resume_id,
        })
    }

    fn cached_context_path(&self, pty_session_id: &str, resume_id: &str) -> Option<PathBuf> {
        self.context_file_cache.lock().ok().and_then(|cache| {
            cache
                .get(pty_session_id)
                .and_then(|entry| (entry.resume_id == resume_id).then(|| entry.path.clone()))
        })
    }

    fn read_context_snapshot(
        &self,
        request: &ContextRequest,
        path: &Path,
        observed_at: i64,
    ) -> ContextUsageSnapshot {
        let metadata = match fs::metadata(path) {
            Ok(metadata) => metadata,
            Err(error) => {
                warn!(path = %path.display(), err = %error, "Failed to read context usage metadata");
                return ContextUsageSnapshot::error("SOURCE_UNAVAILABLE", observed_at);
            }
        };
        let file_len = metadata.len();
        let modified_at_ms = modified_mtime_ms(&metadata);
        let file_identity = file_identity(&metadata);
        let cached = self
            .context_file_cache
            .lock()
            .ok()
            .and_then(|cache| cache.get(&request.pty_session_id).cloned());
        if let Some(entry) = cached.as_ref().filter(|entry| {
            entry.path == path
                && entry.resume_id == request.resume_id
                && entry.file_identity == file_identity
                && entry.file_len == file_len
                && entry.modified_at_ms == modified_at_ms
        }) {
            return self.context_observation_snapshot(
                request,
                entry.observation.as_ref(),
                observed_at,
            );
        }
        let reusable = cached.as_ref().filter(|entry| {
            entry.path == path
                && entry.resume_id == request.resume_id
                && entry.file_identity == file_identity
                && entry.file_len < file_len
                && modified_at_ms >= entry.modified_at_ms
        });
        let from_offset = reusable.map(|entry| entry.byte_offset).unwrap_or(0);
        let (new_observation, byte_offset) = match request.context.read_latest(path, from_offset) {
            Ok(value) => value,
            Err(error) => {
                warn!(path = %path.display(), err = %error, "Failed to read context usage");
                return ContextUsageSnapshot::error("SOURCE_UNAVAILABLE", observed_at);
            }
        };
        // Only an appended tail of the same transcript may omit a usage line.
        // A new resume/path, replaced or truncated file must start with unknown usage.
        let observation =
            new_observation.or_else(|| reusable.and_then(|entry| entry.observation.clone()));
        if let Ok(mut cache) = self.context_file_cache.lock() {
            cache.insert(
                request.pty_session_id.clone(),
                ContextFileCache {
                    path: path.to_path_buf(),
                    resume_id: request.resume_id.clone(),
                    file_identity,
                    file_len,
                    modified_at_ms,
                    byte_offset,
                    observation: observation.clone(),
                },
            );
        }
        self.context_observation_snapshot(request, observation.as_ref(), observed_at)
    }

    async fn refresh_usage_stats_from_cache_logged(self: Arc<Self>) {
        if !self.background_write_gate.allows_writes() {
            debug!("Usage stats background scan skipped: database writes are paused");
            return;
        }
        // A spawned async task still occupies a Tokio worker until it yields.
        // Directory walks, transcript parsing and SQLite belong on the blocking pool.
        match tokio::task::spawn_blocking(move || self.refresh_usage_stats_from_cache()).await {
            Ok(Ok(())) => {}
            Ok(Err(error)) => warn!(err = %error, "Usage stats refresh failed"),
            Err(error) => warn!(err = %error, "Usage stats scan task failed"),
        }
    }

    async fn refresh_wsl_distros(&self) {
        #[cfg(target_os = "windows")]
        {
            // 门控：设置禁用或 WSL VM 没在跑时不执行 wsl.exe（--list --verbose 会拉起
            // wslservice），并清空缓存防止 stale Running 条目触发 \\wsl$ 扫描。
            if !self.wsl_scan_allowed() {
                if let Ok(mut guard) = self.wsl_distros.lock() {
                    guard.clear();
                }
                return;
            }
            match crate::services::wsl_discovery_service::discover(&[]).await {
                Ok(distros) => match self.wsl_distros.lock() {
                    Ok(mut guard) => {
                        *guard = distros;
                    }
                    Err(_) => warn!("Usage stats WSL distro cache lock poisoned"),
                },
                Err(error) => warn!(err = %error, "Failed to discover WSL distros for usage stats"),
            }
        }

        #[cfg(not(target_os = "windows"))]
        {
            if let Ok(mut guard) = self.wsl_distros.lock() {
                guard.clear();
            }
        }
    }

    /// 统计算法版本门：版本变更时清空 scan_state，强制全量重扫重算历史聚合。
    /// 需要重置却拿不到写库许可时返回 `false`，调用方必须停止本轮扫描。
    fn ensure_scan_algo_version(&self) -> bool {
        match self.repo.get_scan_state(USAGE_SCAN_ALGO_VERSION_KEY) {
            Ok(Some(state)) if state.last_byte_offset == USAGE_SCAN_ALGO_VERSION => {}
            Ok(_) => {
                let Some(_permit) = self.background_write_gate.try_write() else {
                    debug!("Usage scan algo upgrade deferred: database writes are paused");
                    return false;
                };
                info!(
                    version = USAGE_SCAN_ALGO_VERSION,
                    "Usage scan algorithm changed; forcing full rescan"
                );
                if let Err(error) = self.repo.clear_all_scan_states() {
                    warn!(err = %error, "Failed to clear usage scan states for algo upgrade");
                    return true;
                }
                if let Err(error) = self.repo.upsert_scan_state(
                    USAGE_SCAN_ALGO_VERSION_KEY,
                    USAGE_SCAN_ALGO_VERSION,
                    0,
                ) {
                    warn!(err = %error, "Failed to record usage scan algo version");
                }
            }
            Err(error) => warn!(err = %error, "Failed to read usage scan algo version"),
        }
        true
    }

    fn extra_account_dirs(&self) -> crate::models::settings::AccountDirSettings {
        self.settings
            .as_ref()
            .map(|settings| settings.get_settings().account_dirs)
            .unwrap_or_default()
    }

    fn scan_all_usage_files(&self) -> Result<()> {
        let wsl_distros = self
            .wsl_distros
            .lock()
            .map(|guard| guard.clone())
            .map_err(|_| anyhow!("Usage stats WSL distro cache lock poisoned"))?;
        // 扫描前实时复核：discovery 缓存最长 50 分钟，期间 WSL 可能已被用户关掉；
        // 若仍按缓存访问 \\wsl$ 会把已停止的 distro 重新唤醒（issue #37 的冷唤醒源）。
        let wsl_vm_running = self.wsl_scan_allowed();
        let mut native = self
            .native_scan_home
            .as_deref()
            .map(RootContext::for_home)
            .unwrap_or_default();
        if self.use_scan_environment_overrides {
            native = native.with_process_env();
        }
        // 登录账号各有自己的目录：它们的会话也要计入用量。
        if let Some(providers) = self.provider_service.as_ref() {
            native = native.with_providers(&providers.list_providers());
        }
        native = native.with_extra_account_dirs(self.extra_account_dirs());
        self.scan_roots(collect_scan_roots(&native, &wsl_distros, wsl_vm_running));
        Ok(())
    }

    fn scan_roots(&self, roots: Vec<ScanRoot>) {
        let mut roots = std::collections::VecDeque::from(roots);
        while let Some(root) = roots.pop_front() {
            let finished = match root.scanner.copies() {
                None => self.scan_root(&root),
                Some(copies) => {
                    // 同一环境下这个 CLI 的所有根一起扫：副本散在各个根里。
                    let in_group = |other: &ScanRoot| {
                        other.scanner.label() == root.scanner.label() && other.origin == root.origin
                    };
                    let mut group = vec![root.clone()];
                    group.extend(roots.iter().filter(|other| in_group(other)).cloned());
                    roots.retain(|other| !in_group(other));
                    self.scan_copied_roots(copies, &group)
                }
            };
            if !finished {
                debug!("Usage scan stopped: database writes are paused");
                break;
            }
        }
    }

    fn list_root_files(&self, root: &ScanRoot) -> Vec<PathBuf> {
        let mut paths = root.scanner.files(&root.path);
        info!(
            cli = root.scanner.label(),
            origin = ?root.origin,
            path = %root.path.display(),
            file_count = paths.len(),
            "Scanning usage stats root"
        );
        paths.retain(|path| path.is_file());
        paths
    }

    /// 扫一个根目录；写库被暂停时返回 `false`，调用方停止整轮扫描。
    fn scan_root(&self, root: &ScanRoot) -> bool {
        self.list_root_files(root)
            .iter()
            .all(|path| self.may_continue(root, path, self.scan_root_file(root, path)))
    }

    /// 几个根里相对路径相同的文件合成一条记录，记在第一个根（默认目录）的路径下，不管那里有没有
    /// 这个文件。这样会话复制、搬走、再搬回来，都还是同一条。返回值同 [`Self::scan_root`]。
    fn scan_copied_roots(&self, copies: &dyn SessionCopies, roots: &[ScanRoot]) -> bool {
        let Some(first) = roots.first() else {
            return true;
        };
        let mut by_relative: BTreeMap<PathBuf, Vec<PathBuf>> = BTreeMap::new();
        for root in roots {
            for path in self.list_root_files(root) {
                let relative = path.strip_prefix(&root.path).unwrap_or(&path).to_path_buf();
                by_relative.entry(relative).or_default().push(path);
            }
        }
        by_relative.into_iter().all(|(relative, files)| {
            let recorded_as = first.path.join(relative);
            let result = self.scan_copies(first.scanner, copies, &files, &recorded_as);
            self.may_continue(first, &recorded_as, result)
        })
    }

    /// 记下单个文件的失败（不影响其他文件）；写库被暂停时返回 `false`。
    fn may_continue(&self, root: &ScanRoot, path: &Path, result: Result<()>) -> bool {
        let Err(error) = result else {
            return true;
        };
        if error.to_string() == crate::services::BACKGROUND_WRITES_PAUSED {
            return false;
        }
        let cli = root.scanner.label();
        let first_failure = self
            .scan_failure_warned
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(path.to_path_buf());
        if first_failure {
            warn!(
                cli,
                origin = ?root.origin,
                path = %path.display(),
                err = %error,
                "Failed to scan usage file (further failures for this file are logged at debug)"
            );
        } else {
            tracing::debug!(
                cli,
                path = %path.display(),
                err = %error,
                "Failed to scan usage file (repeat)"
            );
        }
        true
    }

    /// `files` 是同一会话的全部副本，合成一份以 `recorded_as` 的名义落库。
    ///
    /// 默认目录那份沿用以前的扫描状态，没有别的副本时与普通文件完全一样（升级后不重读）；
    /// 其余副本的状态另存一个键，原键只说明「它以前单独记过账」，要撤掉。
    ///
    /// 副本的状态里带着合并批次：某份副本缺席时（目录从设置里移除、盘没挂上）若重算过，
    /// 它回来后即使没变也要重新并进来。只是缺席、其余没变则不重算，已记下的用量保留。
    fn scan_copies(
        &self,
        scanner: &dyn UsageScanner,
        copies: &dyn SessionCopies,
        files: &[PathBuf],
        recorded_as: &Path,
    ) -> Result<()> {
        let mut sources: Vec<(PathBuf, String, u64, i64)> = Vec::new();
        let mut recorded_alone: Vec<String> = Vec::new();
        let mut real_paths = HashSet::new();
        let mut changed = false;
        let batch_key = format!("{COPY_BATCH_PREFIX}{}", recorded_as.to_string_lossy());
        let batch = self.scan_state(&batch_key)?.map(|(batch, _)| batch);
        for path in files {
            let key = path.to_string_lossy().into_owned();
            let state_key = if path == recorded_as {
                key
            } else {
                if self.scan_state(&key)?.is_some_and(|state| state != (0, 0)) {
                    recorded_alone.push(key.clone());
                }
                // 读不了的副本不能拖累其他副本。
                if files.len() > 1 && fs::File::open(path).is_err() {
                    continue;
                }
                format!("{COPY_STATE_PREFIX}{key}")
            };
            // 软链指向的是同一个文件。
            if files.len() > 1
                && !real_paths.insert(path.canonicalize().unwrap_or_else(|_| path.clone()))
            {
                continue;
            }
            let metadata = fs::metadata(path).with_context(|| {
                format!("Failed to read usage jsonl metadata: {}", path.display())
            })?;
            let identity = (metadata.len(), modified_mtime_ms(&metadata));
            let known = match batch {
                Some(batch) if path != recorded_as => Some(in_batch(identity, batch)),
                None if path != recorded_as => None,
                _ => Some(identity),
            };
            changed |= known.is_none() || self.scan_state(&state_key)? != known;
            sources.push((path.clone(), state_key, identity.0, identity.1));
        }
        if sources.is_empty() || (!changed && recorded_alone.is_empty()) {
            return Ok(());
        }

        let paths: Vec<PathBuf> = sources.iter().map(|(path, ..)| path.clone()).collect();
        let scan = copies
            .scan(&paths)
            .map_err(|e| anyhow!(e))
            .with_context(|| format!("Failed to parse usage jsonl: {}", recorded_as.display()))?;
        let aggregated = self.aggregate(scanner, &paths[0], &scan);
        let _permit = self
            .background_write_gate
            .try_write()
            .ok_or_else(|| anyhow!(crate::services::BACKGROUND_WRITES_PAUSED))?;
        self.store_usage(&recorded_as.to_string_lossy(), aggregated)?;
        for key in &recorded_alone {
            self.repo
                .delete_jsonl_stats(key)
                .and_then(|()| self.repo.upsert_scan_state(key, 0, 0))
                .map_err(|e| anyhow!(e))?;
        }
        // 状态最后写：中途失败的话下一轮会重来。
        let save = |key: &str, (len, mtime_ms): (u64, i64)| {
            self.repo
                .upsert_scan_state(key, len, mtime_ms)
                .map_err(|e| anyhow!(e))
                .context("Failed to update usage scan state")
        };
        let default_key = recorded_as.to_string_lossy();
        let only_default = sources.iter().all(|(path, ..)| path == recorded_as);
        let new_batch = stable_hash(&sources);
        if !only_default || batch.is_some() {
            save(&batch_key, (new_batch, 0))?;
        }
        if sources.iter().all(|(path, ..)| path != recorded_as)
            && self.scan_state(&default_key)?.is_some()
        {
            save(&default_key, (0, 0))?;
        }
        for (path, state_key, len, mtime_ms) in &sources {
            let identity = (*len, *mtime_ms);
            let state = if path == recorded_as {
                identity
            } else {
                in_batch(identity, new_batch)
            };
            save(state_key, state)?;
        }
        Ok(())
    }

    /// 上次扫描时的（大小，修改时间）。
    fn scan_state(&self, key: &str) -> Result<Option<(u64, i64)>> {
        Ok(self
            .repo
            .get_scan_state(key)
            .map_err(|e| anyhow!(e))
            .with_context(|| format!("Failed to read scan state: {key}"))?
            .map(|state| (state.last_byte_offset, state.last_mtime_ms)))
    }

    fn scan_root_file(&self, root: &ScanRoot, path: &Path) -> Result<()> {
        let relative = path.strip_prefix(&root.path).unwrap_or(path);
        match &root.twin {
            None => self.scan_file(root.scanner, path),
            Some(Twin::Relocated(dir)) => {
                let copy = dir.join(relative);
                let source = if file_len(&copy) > file_len(path) {
                    &copy
                } else {
                    path
                };
                self.scan_file_as(root.scanner, source, path)
            }
            Some(Twin::Default(dir)) => {
                let original = dir.join(relative);
                if original.is_file() {
                    // 扫默认目录时已经算过；这份以前单独记过的话要撤掉。
                    return self.forget_file(path);
                }
                let counted = self
                    .repo
                    .get_scan_state(&original.to_string_lossy())
                    .map_err(|e| anyhow!(e))?
                    .is_some();
                if counted {
                    // 默认目录里那份记过账后被删（例如整个目录搬走）：旧行还在，沿用它的路径。
                    self.forget_file(path)?;
                    return self.scan_file_as(root.scanner, path, &original);
                }
                self.scan_file(root.scanner, path)
            }
        }
    }

    /// 撤掉一份文件已落库的用量。扫描状态归零，以后再轮到它时会重扫。
    fn forget_file(&self, path: &Path) -> Result<()> {
        let key = path.to_string_lossy();
        let state = self.repo.get_scan_state(&key).map_err(|e| anyhow!(e))?;
        if state.is_none_or(|state| (state.last_byte_offset, state.last_mtime_ms) == (0, 0)) {
            return Ok(());
        }
        let _permit = self
            .background_write_gate
            .try_write()
            .ok_or_else(|| anyhow!(crate::services::BACKGROUND_WRITES_PAUSED))?;
        self.repo
            .delete_jsonl_stats(&key)
            .and_then(|()| self.repo.upsert_scan_state(&key, 0, 0))
            .map_err(|e| anyhow!(e))
    }

    fn scan_file(&self, scanner: &dyn UsageScanner, path: &Path) -> Result<()> {
        self.scan_file_as(scanner, path, path)
    }

    /// 读 `path`，以 `recorded_as` 的名义落库。
    fn scan_file_as(
        &self,
        scanner: &dyn UsageScanner,
        path: &Path,
        recorded_as: &Path,
    ) -> Result<()> {
        let path_string = recorded_as.to_string_lossy().to_string();
        let metadata = fs::metadata(path)
            .with_context(|| format!("Failed to read usage jsonl metadata: {}", path.display()))?;
        let len = metadata.len();
        let mtime_ms = modified_mtime_ms(&metadata);
        let state = self
            .repo
            .get_scan_state(&path_string)
            .map_err(|e| anyhow!(e))
            .with_context(|| format!("Failed to read scan state: {}", path.display()))?;

        // 优化：mtime + size 都没变 → 文件未动，跳过 IO
        if let Some(ref s) = state {
            if s.last_mtime_ms == mtime_ms && s.last_byte_offset == len {
                return Ok(());
            }
        }

        // 全文件重读 + REPLACE 该文件在各统计表里的行（幂等）。
        // 不再用增量 byte_offset，因为 REPLACE 语义要求 deltas 是"文件当前完整状态的聚合"。
        let scan = scanner
            .scan(path)
            .map_err(|e| anyhow!(e))
            .with_context(|| format!("Failed to parse usage jsonl: {}", path.display()))?;

        // 归属工作空间（Codex / Pi 会重新打开并解析会话文件）和聚合都在取许可之前做完：
        // 许可只包住下面两次写，慢文件系统不挡只读切换（docs/123 S2b）。
        let aggregated = self.aggregate(scanner, path, &scan);
        let _permit = self
            .background_write_gate
            .try_write()
            .ok_or_else(|| anyhow!(crate::services::BACKGROUND_WRITES_PAUSED))?;
        self.store_usage(&path_string, aggregated)?;

        // scan_state 现在只是 "mtime + size 缓存"，下次靠它跳过未变文件
        self.repo
            .upsert_scan_state(&path_string, len, mtime_ms)
            .map_err(|e| anyhow!(e))
            .context("Failed to update usage scan state")?;
        Ok(())
    }

    /// `path` 用来认会话属于哪个工作空间。没有任何用量与提问时返回 `None`。
    fn aggregate(
        &self,
        scanner: &dyn UsageScanner,
        path: &Path,
        scan: &SessionUsageScan,
    ) -> Option<AggregatedUsage> {
        if scan.entries.is_empty() && scan.turn_dates.is_empty() {
            return None;
        }
        let cli_tool = scanner.label();
        let workspace = self.resolve_session_workspace(scanner, path);
        Some((
            usage_activity::aggregate_scan(cli_tool, &workspace, scan),
            usage_activity::aggregate_models(cli_tool, &workspace, scan),
            usage_activity::session_record(cli_tool, &workspace, scan),
        ))
    }

    /// 先删该文件所有旧行再写新的（同一事务）→ 文件被截断 / 某 date 被删后不残留 stale 数据。
    /// 调用方持有写库许可。
    fn store_usage(&self, recorded_as: &str, aggregated: Option<AggregatedUsage>) -> Result<()> {
        match aggregated {
            Some((deltas, models, session)) => self
                .repo
                .replace_file_usage(recorded_as, &deltas, &models, session.as_ref())
                .map_err(|e| anyhow!(e))
                .context("Failed to upsert usage stats"),
            None => self
                .repo
                .delete_jsonl_stats(recorded_as)
                .map_err(|e| anyhow!(e))
                .context("Failed to clear previous usage stats for file"),
        }
    }

    fn resolve_pty_context(&self, session_id: &str) -> (String, String) {
        match self.launch_history.find_by_pty_session_id(session_id) {
            Ok(Some(record)) => (
                normalize_cli(&record.cli_tool, UNKNOWN_CLI),
                normalize_workspace(record.workspace_name.as_deref()),
            ),
            Ok(None) => (UNKNOWN_CLI.to_string(), GLOBAL_WORKSPACE.to_string()),
            Err(error) => {
                warn!(session_id = %session_id, err = %error, "Failed to resolve usage pty context");
                (UNKNOWN_CLI.to_string(), GLOBAL_WORKSPACE.to_string())
            }
        }
    }

    fn resolve_session_workspace(&self, scanner: &dyn UsageScanner, path: &Path) -> String {
        let session_id = match scanner.session_id(path) {
            Some(session_id) => session_id,
            None => return GLOBAL_WORKSPACE.to_string(),
        };
        match self.launch_history.find_by_resume_session_id(&session_id) {
            Ok(Some(record)) => normalize_workspace(record.workspace_name.as_deref()),
            Ok(None) => GLOBAL_WORKSPACE.to_string(),
            Err(error) => {
                warn!(session_id = %session_id, err = %error, "Failed to resolve usage session workspace");
                GLOBAL_WORKSPACE.to_string()
            }
        }
    }
}

/// 不存在时为 0。
fn file_len(path: &Path) -> u64 {
    fs::metadata(path).map_or(0, |metadata| metadata.len())
}

fn now_millis() -> i64 {
    chrono::Utc::now().timestamp_millis().max(0)
}

fn valid_context_session_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 256
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b':'))
}

#[cfg(test)]
fn ready_claude_snapshot(
    resume_id: &str,
    usage: UsageEntry,
    window_tokens: u64,
    model: Option<String>,
    observed_at: i64,
) -> ContextUsageSnapshot {
    let used = usage
        .token_input
        .saturating_add(usage.token_cache_read)
        .saturating_add(usage.token_cache_creation);
    ready_snapshot(
        resume_id,
        used,
        used,
        window_tokens,
        window_tokens,
        model,
        "claude-jsonl",
        "claude-jsonl",
        observed_at,
    )
}

#[cfg(test)]
const CODEX_RESERVED: u64 = 12_000;

#[cfg(test)]
fn ready_codex_snapshot(
    resume_id: &str,
    _usage: UsageEntry,
    total_tokens: Option<u64>,
    window_tokens: Option<u64>,
    model: Option<String>,
    observed_at: i64,
) -> ContextUsageSnapshot {
    let Some(window) = window_tokens else {
        return unknown_window_snapshot(
            resume_id,
            total_tokens.unwrap_or(0),
            model,
            "codex-jsonl",
            observed_at,
        );
    };
    let Some(raw_used) = total_tokens else {
        return ContextUsageSnapshot::error("USAGE_INVALID", observed_at);
    };
    let Some(effective_window) = window.checked_sub(CODEX_RESERVED) else {
        return unknown_window_snapshot(resume_id, raw_used, model, "codex-jsonl", observed_at);
    };
    if effective_window == 0 {
        return unknown_window_snapshot(resume_id, raw_used, model, "codex-jsonl", observed_at);
    }
    let effective_used = raw_used.saturating_sub(CODEX_RESERVED);
    ready_snapshot(
        resume_id,
        raw_used,
        effective_used,
        window,
        effective_window,
        model,
        "codex-jsonl",
        "codex-jsonl",
        observed_at,
    )
}

impl UsageStatsService {
    /// Provider 解析结果。`DefaultFallback` 与 `ProviderModel` 区分开以便
    /// `window_source` 字段精确标识走的是 Provider DB 还是兜底常量（前端诊断
    /// 仍能区分「配了 1M」与「啥都没配默认 1M」）。
    fn provider_window_for_request(
        &self,
        request: &ContextRequest,
        observed_model: Option<&str>,
    ) -> Option<WindowResolution> {
        let provider_service = self.provider_service.as_ref()?;
        let provider_id = request
            .record
            .provider_id
            .as_deref()
            .map(str::trim)
            .filter(|id| !id.is_empty());
        let requested_model_id = request
            .record
            .model_id
            .as_deref()
            .map(str::trim)
            .filter(|id| !id.is_empty());

        if let Some(provider) = match provider_id {
            Some(provider_id) => provider_service.get_provider(provider_id),
            None => provider_service.get_default_provider_for_cli(&request.cli),
        } {
            let model_id = requested_model_id.map(str::to_owned).or_else(|| {
                provider
                    .default_model_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|id| !id.is_empty())
                    .map(str::to_owned)
            });
            if let Some(model_id) = model_id {
                if let Some(matched) = provider
                    .models
                    .into_iter()
                    .find(|model| model.id.trim() == model_id)
                {
                    // 优先 context_window_tokens（数字形式，已 token 计）；
                    // fallback context_size（字符串形式，如 "1m"/"500k"）经 parse_context_size_tokens
                    // 反解——与 ccpanel 行为对齐。
                    if let Some(window) = matched.context_window_tokens {
                        return Some(WindowResolution::ProviderModel(window));
                    }
                    if let Some(size) = matched.context_size.as_deref() {
                        let tokens = crate::utils::parse_context_size_tokens(size);
                        if tokens > 0 {
                            return Some(WindowResolution::ProviderModel(tokens));
                        }
                    }
                }
            }
        }

        // A restored launch can have stale or incomplete provider metadata in
        // launch_history. The CLI's observed model is authoritative for the
        // response, so use it to find the configured context window globally.
        if let Some(observed_model) = observed_model.map(str::trim) {
            if !observed_model.is_empty() {
                // 第一层：observed model 自带 `[<size>]` 后缀时（注入 `ANTHROPIC_MODEL`
                // 拼了 `[1m]` 就会这样），直接反解拿 token 数——这与 ccpanel
                // `parse_context_window_from_model` 同源。
                let from_suffix = crate::utils::parse_context_window_from_model(observed_model);
                if from_suffix > 0 {
                    return Some(WindowResolution::ProviderModel(from_suffix));
                }
                // 第二层：observed model 名在所有 Provider 的 model.id 里能命中
                // （先看 context_window_tokens，再看 context_size）。
                if let Some(matched) = provider_service
                    .list_providers()
                    .into_iter()
                    .flat_map(|provider| provider.models)
                    .find(|model| model.id.trim().eq_ignore_ascii_case(observed_model))
                {
                    if let Some(window) = matched.context_window_tokens {
                        return Some(WindowResolution::ProviderModel(window));
                    }
                    if let Some(size) = matched.context_size.as_deref() {
                        let tokens = crate::utils::parse_context_size_tokens(size);
                        if tokens > 0 {
                            return Some(WindowResolution::ProviderModel(tokens));
                        }
                    }
                }
            }
        }

        // 兜底：三层 lookup 全 miss 时给个保守值，让状态栏仍能显示百分比。
        // 没声明兜底值的 CLI 走 WINDOW_UNKNOWN。
        request
            .context
            .policy()
            .default_window
            .map(WindowResolution::DefaultFallback)
    }

    fn context_observation_snapshot(
        &self,
        request: &ContextRequest,
        observation: Option<&ContextObservation>,
        observed_at: i64,
    ) -> ContextUsageSnapshot {
        let Some(observation) = observation else {
            let mut snapshot = ContextUsageSnapshot::waiting("WAITING_FIRST_RESPONSE", observed_at);
            snapshot.agent_session_id = Some(request.resume_id.clone());
            return snapshot;
        };
        let policy = request.context.policy();
        let resolved = match observation.window_tokens {
            Some(window) => Some((window, policy.source)),
            None => self
                .provider_window_for_request(request, observation.model.as_deref())
                .map(|resolution| (resolution.tokens(), resolution.source_label())),
        };
        let effective = resolved.and_then(|(window, source)| {
            let effective = window.checked_sub(policy.reserved_tokens)?;
            (effective > 0).then_some((window, effective, source))
        });
        let snapshot = match effective {
            Some((window, effective_window, window_source)) => ready_snapshot(
                &request.resume_id,
                observation.used_tokens,
                observation
                    .used_tokens
                    .saturating_sub(policy.reserved_tokens),
                window,
                effective_window,
                observation.model.clone(),
                policy.source,
                window_source,
                observed_at,
            ),
            None => unknown_window_snapshot(
                &request.resume_id,
                observation.used_tokens,
                observation.model.clone(),
                policy.source,
                observed_at,
            ),
        };
        with_window_diagnostic(snapshot, observation.window_diagnostic.as_deref())
    }
}

fn cost_reader(cli: &str) -> Option<&'static dyn CostReader> {
    store(cli)?.cost_reader()
}

fn with_window_diagnostic(
    mut snapshot: ContextUsageSnapshot,
    diagnostic_code: Option<&str>,
) -> ContextUsageSnapshot {
    if let Some(diagnostic_code) = diagnostic_code {
        snapshot.diagnostic_code = Some(diagnostic_code.to_string());
    }
    snapshot
}

fn unknown_window_snapshot(
    resume_id: &str,
    used_tokens: u64,
    model: Option<String>,
    usage_source: &str,
    observed_at: i64,
) -> ContextUsageSnapshot {
    ContextUsageSnapshot {
        status: ContextUsageStatus::Ready,
        used_tokens: Some(used_tokens),
        effective_used_tokens: Some(used_tokens),
        window_tokens: None,
        effective_window_tokens: None,
        used_percentage: None,
        remaining_percentage: None,
        model,
        usage_source: Some(usage_source.to_string()),
        window_source: Some("unknown".to_string()),
        agent_session_id: Some(resume_id.to_string()),
        parser_version: Some(CONTEXT_USAGE_PARSER_VERSION.to_string()),
        observed_at,
        diagnostic_code: Some("WINDOW_UNKNOWN".to_string()),
    }
}

#[allow(clippy::too_many_arguments)]
fn ready_snapshot(
    resume_id: &str,
    used: u64,
    effective_used: u64,
    window: u64,
    effective_window: u64,
    model: Option<String>,
    usage_source: &str,
    window_source: &str,
    observed_at: i64,
) -> ContextUsageSnapshot {
    let percent = effective_used
        .checked_mul(100)
        .and_then(|value| value.checked_add(effective_window / 2))
        .map(|value| (value / effective_window).min(100) as u8);
    ContextUsageSnapshot {
        status: ContextUsageStatus::Ready,
        used_tokens: Some(used),
        effective_used_tokens: Some(effective_used),
        window_tokens: Some(window),
        effective_window_tokens: Some(effective_window),
        used_percentage: percent,
        remaining_percentage: percent.map(|value| 100u8.saturating_sub(value)),
        model,
        usage_source: Some(usage_source.to_string()),
        window_source: Some(window_source.to_string()),
        agent_session_id: Some(resume_id.to_string()),
        parser_version: Some(CONTEXT_USAGE_PARSER_VERSION.to_string()),
        observed_at,
        diagnostic_code: None,
    }
}

fn find_context_session_file(
    service: &UsageStatsService,
    request: &ContextRequest,
) -> Option<PathBuf> {
    context_session_roots(service, &request.cli, &request.record)
        .iter()
        .find_map(|root| {
            collect_jsonl_files_limited(root, MAX_CONTEXT_SCAN_FILES)
                .into_iter()
                .find(|path| request.context.is_session_file(path, &request.resume_id))
        })
}

fn context_session_roots(
    service: &UsageStatsService,
    cli: &str,
    record: &crate::repository::LaunchRecord,
) -> Vec<PathBuf> {
    let Some(store) = store(cli) else {
        return Vec::new();
    };
    if record.runtime_kind.eq_ignore_ascii_case("wsl") {
        let distro = record
            .wsl_distro
            .as_deref()
            .map(str::trim)
            .unwrap_or_default();
        let cwd = record.launch_cwd.as_deref().unwrap_or(&record.project_path);
        let cached_default_user = service.wsl_distros.lock().ok().and_then(|distros| {
            distros
                .iter()
                .find(|entry| entry.name.eq_ignore_ascii_case(distro))
                .and_then(|entry| entry.default_user.clone())
        });
        return wsl_home_from_cwd(distro, cwd)
            .or_else(|| wsl_home_from_user(distro, cached_default_user.as_deref()))
            .map(|wsl_home| store.home_roots(&wsl_home))
            .unwrap_or_default();
    }
    // 会话可能跑在某个登录账号或供应商的目录里。按 session id 精确匹配，多找几个目录不会认错会话。
    let mut ctx = RootContext::from_process().with_extra_account_dirs(service.extra_account_dirs());
    if let Some(providers) = service.provider_service.as_ref() {
        let provider_dir = record
            .provider_id
            .as_deref()
            .and_then(|id| providers.get_provider(id.trim()))
            .and_then(|provider| provider.config_dir);
        ctx = ctx
            .with_provider_config_dir(provider_dir.map(PathBuf::from))
            .with_providers(&providers.list_providers());
    }
    session_roots(store, &ctx, RootPurpose::Lookup)
        .into_iter()
        .map(|root| root.dir)
        .collect()
}

fn empty_session_cost(
    status: ContextUsageStatus,
    diagnostic_code: &str,
    observed_at: i64,
) -> SessionCostSnapshot {
    SessionCostSnapshot {
        status,
        cost_usd: None,
        has_unpriced_usage: false,
        input_tokens: 0,
        output_tokens: 0,
        cache_read_tokens: 0,
        cache_write_tokens: 0,
        models: Vec::new(),
        pricing_as_of: PRICING_AS_OF.to_string(),
        agent_session_id: None,
        observed_at,
        diagnostic_code: Some(diagnostic_code.to_string()),
        rate_limits: None,
    }
}

fn wsl_home_from_cwd(distro: &str, cwd: &str) -> Option<PathBuf> {
    if !valid_wsl_distro(distro) {
        return None;
    }
    let normalized = cwd.replace('\\', "/");
    let home_user = normalized
        .strip_prefix("/home/")
        .and_then(|value| value.split('/').next())
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .or_else(|| {
            let lower = normalized.to_ascii_lowercase();
            let marker = format!("//wsl.localhost/{}/home/", distro.to_ascii_lowercase());
            let start = lower.strip_prefix(&marker)?;
            let offset = normalized.len() - start.len();
            normalized[offset..]
                .split('/')
                .next()
                .filter(|value| !value.is_empty())
                .map(str::to_string)
        })?;
    if !valid_context_session_id(&home_user) {
        return None;
    }
    Some(PathBuf::from(format!(
        r"\\wsl$\{}\home\{}",
        distro, home_user
    )))
}

fn wsl_home_from_user(distro: &str, user: Option<&str>) -> Option<PathBuf> {
    let user = user?.trim();
    if !valid_wsl_distro(distro) || !valid_context_session_id(user) {
        return None;
    }
    let home = if user.eq_ignore_ascii_case("root") {
        format!(r"\\wsl$\{}\root", distro)
    } else {
        format!(r"\\wsl$\{}\home\{}", distro, user)
    };
    Some(PathBuf::from(home))
}

fn valid_wsl_distro(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
}

fn apply_row_to_day(day: &mut UsageDayPoint, cli_tool: &str, totals: &UsageTotals) {
    let by_cli = day.by_cli.entry(cli_tool.to_string()).or_default();
    by_cli.char_count += totals.char_count;
    by_cli.token_input += totals.token_input;
    by_cli.token_output += totals.token_output;
    by_cli.token_cache_read += totals.token_cache_read;
    by_cli.token_cache_creation += totals.token_cache_creation;

    match cli_tool {
        "claude" => {
            day.claude_chars += totals.char_count;
            day.claude_tokens_in += totals.token_input;
            day.claude_tokens_out += totals.token_output;
            day.claude_cache_read += totals.token_cache_read;
            day.claude_cache_creation += totals.token_cache_creation;
        }
        "codex" => {
            day.codex_chars += totals.char_count;
            day.codex_tokens_in += totals.token_input;
            day.codex_tokens_out += totals.token_output;
            day.codex_cache_read += totals.token_cache_read;
            day.codex_cache_creation += totals.token_cache_creation;
        }
        _ => {
            day.unknown_chars += totals.char_count;
        }
    }
}

/// 存进扫描状态的哈希；去掉最高位，数据库里是有符号整数。
fn stable_hash(value: &impl std::hash::Hash) -> u64 {
    use std::hash::Hasher;
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish() >> 1
}

/// 副本的扫描状态：大小里掺进合并批次，换了批次就对不上。
fn in_batch((len, mtime_ms): (u64, i64), batch: u64) -> (u64, i64) {
    (stable_hash(&(len, batch)), mtime_ms)
}

fn collect_scan_roots(
    native: &RootContext,
    wsl_distros: &[WslDistro],
    wsl_vm_running: bool,
) -> Vec<ScanRoot> {
    let mut roots = Vec::new();
    push_usage_roots(native, ScanOrigin::Native, &mut roots);

    // VM 已不在跑时忽略缓存里的 Running 条目：访问 \\wsl$ 会重新唤醒 distro
    if !wsl_vm_running {
        return roots;
    }

    for distro in wsl_distros {
        let name = distro.name.trim();
        let user = distro.default_user.as_deref().map(str::trim).unwrap_or("");
        if distro.state != WslDistroState::Running || name.is_empty() || user.is_empty() {
            continue;
        }
        let home = PathBuf::from(format!(r"\\wsl$\{name}\home\{user}"));
        let origin = ScanOrigin::Wsl {
            distro: name.to_string(),
        };
        push_usage_roots(&RootContext::for_home(&home), origin, &mut roots);
    }

    roots
}

fn push_usage_roots(ctx: &RootContext, origin: ScanOrigin, roots: &mut Vec<ScanRoot>) {
    let mut push = |scanner, path: PathBuf, twin| {
        let root = ScanRoot {
            scanner,
            path,
            origin: origin.clone(),
            twin,
        };
        if !roots.iter().any(|known| known.path == root.path) {
            roots.push(root);
        }
    };
    let scanners = || stores().filter_map(|store| Some((store, store.usage_scanner()?)));
    for (store, scanner) in scanners() {
        let relocated = store.relocated_usage_root(ctx);
        let default_dir = ctx
            .home()
            .and_then(|home| store.home_roots(home).into_iter().next());
        for root in session_roots(store, ctx, RootPurpose::Usage) {
            let twin = relocated
                .clone()
                .filter(|_| Some(&root.dir) == default_dir.as_ref())
                .map(Twin::Relocated);
            push(scanner, root.dir, twin);
        }
        if let Some(dir) = relocated {
            push(scanner, dir, default_dir.map(Twin::Default));
        }
    }
    for (store, scanner) in scanners() {
        for path in ctx
            .home()
            .map(|home| store.legacy_usage_roots(home))
            .unwrap_or_default()
        {
            push(scanner, path, None);
        }
    }
}

fn normalize_cli(cli_tool: &str, fallback: &str) -> String {
    let value = cli_tool.trim();
    if value.is_empty() || value == "none" {
        fallback.to_string()
    } else {
        value.to_string()
    }
}

fn normalize_workspace(workspace_name: Option<&str>) -> String {
    workspace_name
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or(GLOBAL_WORKSPACE)
        .to_string()
}

fn modified_mtime_ms(metadata: &fs::Metadata) -> i64 {
    metadata
        .modified()
        .ok()
        .and_then(|modified| modified.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|duration| duration.as_millis().min(i64::MAX as u128) as i64)
        .unwrap_or(0)
}

fn file_identity(metadata: &fs::Metadata) -> (u64, u64) {
    // The resume id is the primary identity. These stable metadata fields detect
    // the common append/truncate/replace cases without platform-specific APIs.
    (metadata.len(), modified_mtime_ms(metadata).max(0) as u64)
}

fn today_string() -> String {
    Local::now().date_naive().format("%Y-%m-%d").to_string()
}

pub fn count_input_chars(raw_text: &str) -> u64 {
    let mut count = 0;
    let mut chars = raw_text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\x1b' {
            if chars.peek() == Some(&'[') {
                let _ = chars.next();
                for next in chars.by_ref() {
                    if ('@'..='~').contains(&next) {
                        break;
                    }
                }
            }
            continue;
        }

        if should_count_input_char(ch) {
            count += 1;
        }
    }
    count
}

fn should_count_input_char(ch: char) -> bool {
    ch == '\t' || (ch >= ' ' && ch != '\u{7f}')
}

#[cfg(test)]
mod tests {
    use super::{
        collect_scan_roots, count_input_chars, ready_claude_snapshot, ready_codex_snapshot,
        ready_snapshot, valid_context_session_id, wsl_home_from_cwd, ContextObservation,
        ContextRequest, RootContext, ScanOrigin, UsageStatsService, DEFAULT_CLAUDE_CONTEXT_TOKENS,
    };
    use crate::models::provider::{Provider, ProviderConfig, ProviderModel, ProviderType};
    use crate::models::{ContextUsageStatus, UsageEntry, WslDistro, WslDistroState};
    use crate::repository::{Database, HistoryRepository, LaunchRecord, UsageStatsRepository};
    use crate::services::{LaunchHistoryService, ProviderService};
    use std::collections::HashMap;
    use std::fs;
    use std::sync::Arc;

    mod identity_regression {
        include!("usage_context_identity_tests.rs");
    }

    mod session_cost_service {
        use super::super::{cost_reader, CostLedger, SessionCostEntry, UsageStatsService};
        use crate::models::ContextUsageStatus;
        use crate::repository::{Database, HistoryRepository, UsageStatsRepository};
        use crate::services::LaunchHistoryService;
        use serde_json::json;
        use std::fs;
        use std::path::Path;
        use std::sync::Arc;

        const PTY: &str = "pty-cost";
        const RESUME: &str = "11111111-2222-3333-4444-555555555555";

        fn service_with_launch(cli: &str, resume: Option<&str>) -> UsageStatsService {
            let db = Arc::new(Database::new_in_memory().unwrap());
            let history = Arc::new(LaunchHistoryService::new(Arc::new(HistoryRepository::new(
                db.clone(),
            ))));
            history
                .add_with_pty_session(
                    "project", "project", "/repo", PTY, cli, "local", None, None, None, None, None,
                    None, None, None, None, None,
                )
                .unwrap();
            if let Some(resume) = resume {
                history
                    .update_resume_session_with_source_by_pty(PTY, resume, "issued")
                    .unwrap();
            }
            UsageStatsService::new(Arc::new(UsageStatsRepository::new(db)), history)
        }

        fn seed_transcript(service: &UsageStatsService, path: &Path, resume: &str) {
            service.session_costs.lock().unwrap().insert(
                PTY.to_string(),
                SessionCostEntry {
                    path: path.to_path_buf(),
                    resume_id: resume.to_string(),
                    ledger: CostLedger::default(),
                },
            );
        }

        fn assistant_line(id: &str, input: u64) -> String {
            format!(
                "{}\n",
                json!({
                    "type": "assistant",
                    "message": {
                        "id": id,
                        "model": "claude-opus-5-5",
                        "usage": { "input_tokens": input },
                    },
                })
            )
        }

        #[test]
        fn codex_rate_limits_ride_along_with_the_cost_snapshot() {
            let temp = tempfile::tempdir().unwrap();
            let rollout = temp.path().join(format!("rollout-{RESUME}.jsonl"));
            let limits_only = json!({
                "timestamp": "2026-11-06T00:53:50.319Z",
                "type": "event_msg",
                "payload": {
                    "type": "token_count",
                    "info": null,
                    "rate_limits": {
                        "primary": {"used_percent": 35.0, "window_minutes": 10080, "resets_at": 1_794_212_338},
                        "secondary": null,
                        "plan_type": "pro",
                    },
                },
            });
            fs::write(&rollout, format!("{limits_only}\n")).unwrap();
            let service = service_with_launch("codex", Some(RESUME));
            seed_transcript(&service, &rollout, RESUME);

            let waiting = service.session_cost_for_pty(PTY);
            assert_eq!(waiting.status, ContextUsageStatus::Waiting);
            let limits = waiting
                .rate_limits
                .expect("limits before the first priced call");
            assert_eq!(limits.plan_type.as_deref(), Some("pro"));
            assert_eq!(limits.windows[0].used_percent, 35.0);
            assert_eq!(limits.windows[0].resets_at, Some(1_794_212_338_000));
        }

        #[test]
        fn claude_cost_snapshot_has_no_rate_limits() {
            let temp = tempfile::tempdir().unwrap();
            let main = temp.path().join(format!("{RESUME}.jsonl"));
            fs::write(&main, assistant_line("msg_1", 10)).unwrap();
            let service = service_with_launch("claude", Some(RESUME));
            seed_transcript(&service, &main, RESUME);
            let snapshot = service.session_cost_for_pty(PTY);
            assert_eq!(snapshot.status, ContextUsageStatus::Ready);
            assert!(snapshot.rate_limits.is_none());
        }

        #[test]
        fn side_files_are_the_subagent_transcripts_of_that_session_only() {
            let temp = tempfile::tempdir().unwrap();
            let main = temp.path().join("session-a.jsonl");
            let subagents = temp.path().join("session-a/subagents");
            let other = temp.path().join("session-b/subagents");
            fs::create_dir_all(&subagents).unwrap();
            fs::create_dir_all(&other).unwrap();
            fs::write(&main, "").unwrap();
            fs::write(subagents.join("agent-1.jsonl"), "").unwrap();
            fs::write(subagents.join("agent-1.meta.json"), "").unwrap();
            fs::write(other.join("agent-2.jsonl"), "").unwrap();

            let files = cost_reader("claude").unwrap().side_files(&main);
            assert_eq!(files.len(), 1);
            assert!(files[0].ends_with("session-a/subagents/agent-1.jsonl"));
            assert!(cost_reader("codex").unwrap().side_files(&main).is_empty());
        }

        #[test]
        fn cost_accumulates_across_polls_and_includes_subagents() {
            let temp = tempfile::tempdir().unwrap();
            let main = temp.path().join(format!("{RESUME}.jsonl"));
            let subagents = temp.path().join(RESUME).join("subagents");
            fs::create_dir_all(&subagents).unwrap();
            fs::write(&main, assistant_line("m1", 1_000_000)).unwrap();
            fs::write(
                subagents.join("agent-1.jsonl"),
                assistant_line("s1", 500_000),
            )
            .unwrap();
            let service = service_with_launch("claude", Some(RESUME));
            seed_transcript(&service, &main, RESUME);

            let first = service.session_cost_for_pty(PTY);
            assert_eq!(first.status, ContextUsageStatus::Ready);
            assert_eq!(first.cost_usd, Some(6.0));
            assert_eq!(first.agent_session_id.as_deref(), Some(RESUME));
            assert_eq!(first.diagnostic_code, None);

            let mut updated = fs::read_to_string(&main).unwrap();
            updated.push_str(&assistant_line("m2", 1_000_000));
            fs::write(&main, updated).unwrap();
            assert_eq!(service.session_cost_for_pty(PTY).cost_usd, Some(10.0));
        }

        #[test]
        fn cost_of_a_cleared_session_does_not_carry_over() {
            let temp = tempfile::tempdir().unwrap();
            let main = temp.path().join("old.jsonl");
            fs::write(&main, assistant_line("m1", 1_000_000)).unwrap();
            let service = service_with_launch("claude", Some(RESUME));
            seed_transcript(&service, &main, "previous-resume-id");

            // 缓存的账属于旧 resume id：丢弃，并且这个 UUID 在任何根目录下都找不到。
            let snapshot = service.session_cost_for_pty(PTY);
            assert_eq!(snapshot.cost_usd, None);
            assert_eq!(snapshot.status, ContextUsageStatus::Waiting);
            assert_eq!(
                snapshot.diagnostic_code.as_deref(),
                Some("WAITING_FIRST_RESPONSE")
            );
        }

        #[test]
        fn invalidation_forgets_the_ledger() {
            let temp = tempfile::tempdir().unwrap();
            let main = temp.path().join("session.jsonl");
            fs::write(&main, "").unwrap();
            let service = service_with_launch("claude", Some(RESUME));
            seed_transcript(&service, &main, RESUME);
            service.invalidate_context_usage(PTY);
            assert!(service.session_costs.lock().unwrap().is_empty());
        }

        #[test]
        fn no_usage_yet_is_waiting_not_zero_dollars() {
            let temp = tempfile::tempdir().unwrap();
            let main = temp.path().join("session.jsonl");
            fs::write(&main, "{}\n").unwrap();
            let service = service_with_launch("claude", Some(RESUME));
            seed_transcript(&service, &main, RESUME);
            let snapshot = service.session_cost_for_pty(PTY);
            assert_eq!(snapshot.status, ContextUsageStatus::Waiting);
            assert_eq!(snapshot.cost_usd, None);
            assert_eq!(snapshot.agent_session_id.as_deref(), Some(RESUME));
        }

        #[test]
        fn session_without_a_resume_id_is_waiting() {
            let service = service_with_launch("claude", None);
            let snapshot = service.session_cost_for_pty(PTY);
            assert_eq!(snapshot.status, ContextUsageStatus::Waiting);
        }

        #[test]
        fn clis_without_a_cost_parser_report_unsupported() {
            for (cli, resume) in [("pi", Some(RESUME)), ("gemini", None)] {
                let service = service_with_launch(cli, resume);
                let snapshot = service.session_cost_for_pty(PTY);
                assert_eq!(
                    snapshot.diagnostic_code.as_deref(),
                    Some("RUNTIME_UNSUPPORTED"),
                    "{cli}"
                );
            }
        }

        #[test]
        fn unknown_pty_is_an_error_and_releases_the_read_guard() {
            let service = service_with_launch("claude", Some(RESUME));
            let snapshot = service.session_cost_for_pty("missing-pty");
            assert_eq!(
                snapshot.diagnostic_code.as_deref(),
                Some("SESSION_NOT_FOUND")
            );
            assert!(service.session_cost_reads.lock().unwrap().is_empty());
        }
    }

    fn wsl_distro(name: &str, state: WslDistroState, default_user: Option<&str>) -> WslDistro {
        WslDistro {
            name: name.to_string(),
            state,
            wsl_version: 2,
            is_default: false,
            default_user: default_user.map(str::to_string),
            already_imported: false,
        }
    }

    #[test]
    fn count_input_chars_cases() {
        for (raw, expected) in [
            ("hello", 5),
            // unicode 按字符计
            ("中文", 2),
            // 剥离 ANSI 序列
            ("a\x1b[31mred\x1b[0m", 4),
            // 剥离控制字符，tab 除外
            ("a\x03b", 2),
            ("a\tb", 3),
        ] {
            assert_eq!(count_input_chars(raw), expected, "raw: {raw:?}");
        }
    }

    #[test]
    fn context_session_id_validation_rejects_path_input() {
        assert!(valid_context_session_id("session-123"));
        assert!(!valid_context_session_id("../session-123"));
        assert!(!valid_context_session_id(""));
    }

    #[test]
    fn claude_context_uses_input_and_cache_tokens_without_output() {
        let snapshot = ready_claude_snapshot(
            "claude-session",
            UsageEntry {
                date: "2026-01-01".to_string(),
                token_input: 10,
                token_output: 900,
                token_cache_read: 30,
                token_cache_creation: 40,
                model: None,
            },
            1_000_000,
            Some("claude-sonnet".to_string()),
            1,
        );

        assert_eq!(snapshot.status, ContextUsageStatus::Ready);
        assert_eq!(snapshot.used_tokens, Some(80));
        assert_eq!(snapshot.used_percentage, Some(0));
        assert_eq!(snapshot.window_source.as_deref(), Some("claude-jsonl"));
    }

    #[test]
    fn codex_context_applies_the_12k_effective_baseline() {
        let snapshot = ready_codex_snapshot(
            "codex-session",
            UsageEntry {
                date: "2026-01-01".to_string(),
                token_input: 100_000,
                token_output: 39_000,
                token_cache_read: 0,
                token_cache_creation: 0,
                model: None,
            },
            Some(139_000),
            Some(353_000),
            Some("gpt-5.6-sol".to_string()),
            1,
        );

        assert_eq!(snapshot.used_tokens, Some(139_000));
        assert_eq!(snapshot.effective_used_tokens, Some(127_000));
        assert_eq!(snapshot.effective_window_tokens, Some(341_000));
        assert_eq!(snapshot.used_percentage, Some(37));
    }

    #[test]
    fn percentage_overflow_returns_null_without_losing_raw_usage() {
        let snapshot = ready_snapshot(
            "overflow-session",
            u64::MAX,
            u64::MAX,
            1_000,
            1_000,
            None,
            "claude-jsonl",
            "claude-jsonl",
            1,
        );

        assert_eq!(snapshot.used_tokens, Some(u64::MAX));
        assert_eq!(snapshot.used_percentage, None);
        assert_eq!(snapshot.remaining_percentage, None);
    }

    fn context_request(cli: &str, model_id: Option<&str>) -> ContextRequest {
        ContextRequest {
            context: super::store(cli)
                .and_then(|store| store.context_reader())
                .unwrap(),
            record: LaunchRecord {
                id: 1,
                project_id: "project".to_string(),
                project_name: "Project".to_string(),
                project_path: "/tmp/project".to_string(),
                launched_at: "2026-01-01T00:00:00Z".to_string(),
                pty_session_id: Some("pty".to_string()),
                resume_session_id: Some("resume".to_string()),
                cli_tool: cli.to_string(),
                runtime_kind: "local".to_string(),
                wsl_distro: None,
                last_prompt: None,
                workspace_name: None,
                workspace_path: None,
                launch_cwd: None,
                provider_id: Some("provider".to_string()),
                provider_account_id: None,
                model_id: model_id.map(str::to_string),
                provider_selection: None,
                launch_profile_id: None,
                workspace_snapshot_id: None,
                resume_source: None,
                launch_status: None,
                failure_reason: None,
            },
            pty_session_id: "pty".to_string(),
            cli: cli.to_string(),
            resume_id: "resume".to_string(),
        }
    }

    fn provider_aware_service(default_model_id: Option<&str>) -> UsageStatsService {
        let db = Arc::new(Database::new_in_memory().expect("in-memory db"));
        let history = Arc::new(LaunchHistoryService::new(Arc::new(HistoryRepository::new(
            db.clone(),
        ))));
        let usage_repo = Arc::new(UsageStatsRepository::new(db));
        let config_path = tempfile::tempdir().expect("provider temp dir");
        let provider = Provider {
            id: "provider".to_string(),
            name: "Provider".to_string(),
            provider_type: ProviderType::Anthropic,
            api_key: None,
            base_url: None,
            region: None,
            project_id: None,
            aws_profile: None,
            config_dir: None,
            models: vec![ProviderModel {
                id: "claude-configured".to_string(),
                label: None,
                default_effort: None,
                context_window_tokens: Some(1_000_000),
                context_size: None,
                hidden: false,
            }],
            default_model_id: default_model_id.map(str::to_string),
            codex_wire_api: None,
            is_default: true,
            ..Provider::default()
        };
        let mut default_provider_ids = HashMap::new();
        default_provider_ids.insert("claude".to_string(), "other-provider".to_string());
        let other_provider = Provider {
            id: "other-provider".to_string(),
            name: "Other Provider".to_string(),
            provider_type: ProviderType::Anthropic,
            api_key: None,
            base_url: None,
            region: None,
            project_id: None,
            aws_profile: None,
            config_dir: None,
            models: vec![ProviderModel {
                id: "MiniMax-M3-highspeed".to_string(),
                label: None,
                default_effort: None,
                context_window_tokens: Some(1_000_000),
                context_size: None,
                hidden: false,
            }],
            default_model_id: Some("MiniMax-M3-highspeed".to_string()),
            codex_wire_api: None,
            is_default: false,
            ..Provider::default()
        };
        let config = ProviderConfig {
            schema_version: 0,
            providers: vec![provider, other_provider],
            default_provider_ids,
            default_provider_ids_version: 2,
            default_is_system: false,
        };
        let path = config_path.path().join("providers.json");
        fs::write(
            &path,
            serde_json::to_string(&config).expect("provider json"),
        )
        .expect("write provider config");
        let providers = Arc::new(ProviderService::new(path));
        UsageStatsService::new_with_provider(usage_repo, history, providers)
    }

    #[test]
    fn claude_context_uses_launch_provider_window_when_jsonl_has_none() {
        let service = provider_aware_service(None);
        let request = context_request("claude", Some("claude-configured"));
        let snapshot = service.context_observation_snapshot(
            &request,
            Some(&ContextObservation {
                used_tokens: 80_000,
                window_tokens: None,
                window_diagnostic: None,
                model: Some("claude-configured".to_string()),
            }),
            1,
        );

        assert_eq!(snapshot.window_tokens, Some(1_000_000));
        assert_eq!(snapshot.window_source.as_deref(), Some("provider-model"));
        assert_eq!(snapshot.diagnostic_code, None);
    }

    /// 可用窗口算下来是 0 时显示未知，不拿它当分母。窗口来自记录还是供应商都走这同一处判断；
    /// 供应商配置里填 0 在 `ProviderService` 加载时就被拒绝，到不了这里。
    #[test]
    fn a_zero_window_is_reported_as_unknown() {
        let service = provider_aware_service(None);
        for (cli, window) in [("claude", 0), ("codex", 0), ("codex", 12_000)] {
            let snapshot = service.context_observation_snapshot(
                &context_request(cli, Some("claude-configured")),
                Some(&ContextObservation {
                    used_tokens: 80_000,
                    window_tokens: Some(window),
                    window_diagnostic: None,
                    model: Some("claude-configured".to_string()),
                }),
                1,
            );
            assert_eq!(
                snapshot.diagnostic_code.as_deref(),
                Some("WINDOW_UNKNOWN"),
                "{cli} {window}: {snapshot:?}"
            );
            assert_eq!(snapshot.used_tokens, Some(80_000));
            assert_eq!(snapshot.window_tokens, None);
            assert_eq!(snapshot.used_percentage, None);
        }
    }

    #[test]
    fn provider_fallback_preserves_an_invalid_jsonl_window_diagnostic() {
        let service = provider_aware_service(None);
        let request = context_request("claude", Some("claude-configured"));
        let snapshot = service.context_observation_snapshot(
            &request,
            Some(&ContextObservation {
                used_tokens: 80_000,
                window_tokens: None,
                window_diagnostic: Some("WINDOW_INVALID".to_string()),
                model: Some("claude-configured".to_string()),
            }),
            1,
        );

        assert_eq!(snapshot.window_tokens, Some(1_000_000));
        assert_eq!(snapshot.window_source.as_deref(), Some("provider-model"));
        assert_eq!(snapshot.diagnostic_code.as_deref(), Some("WINDOW_INVALID"));
    }

    #[test]
    fn context_uses_observed_model_when_launch_provider_metadata_is_stale() {
        let service = provider_aware_service(None);
        let request = context_request("claude", Some("MiniMax-M3-highspeed"));
        let snapshot = service.context_observation_snapshot(
            &request,
            Some(&ContextObservation {
                used_tokens: 56_000,
                window_tokens: None,
                window_diagnostic: None,
                model: Some("MiniMax-M3-highspeed".to_string()),
            }),
            1,
        );

        assert_eq!(snapshot.window_tokens, Some(1_000_000));
        assert_eq!(snapshot.used_percentage, Some(6));
        assert_eq!(snapshot.window_source.as_deref(), Some("provider-model"));
    }

    #[test]
    fn context_without_model_uses_the_launch_provider_default() {
        let service = provider_aware_service(Some("claude-configured"));
        let request = context_request("claude", None);
        let snapshot = service.context_observation_snapshot(
            &request,
            Some(&ContextObservation {
                used_tokens: 80_000,
                window_tokens: None,
                window_diagnostic: None,
                model: None,
            }),
            1,
        );

        assert_eq!(snapshot.window_tokens, Some(1_000_000));
        assert_eq!(snapshot.window_source.as_deref(), Some("provider-model"));
    }

    #[test]
    fn codex_runtime_window_wins_over_provider_metadata() {
        let service = provider_aware_service(None);
        let request = context_request("codex", Some("claude-configured"));
        let snapshot = service.context_observation_snapshot(
            &request,
            Some(&ContextObservation {
                used_tokens: 139_000,
                window_tokens: Some(353_000),
                window_diagnostic: None,
                model: Some("claude-configured".to_string()),
            }),
            1,
        );

        assert_eq!(snapshot.window_tokens, Some(353_000));
        assert_eq!(snapshot.effective_window_tokens, Some(341_000));
        assert_eq!(snapshot.window_source.as_deref(), Some("codex-jsonl"));
    }

    #[test]
    fn pi_context_uses_provider_window_and_pi_usage_source() {
        let service = provider_aware_service(None);
        let request = context_request("pi", Some("claude-configured"));
        let snapshot = service.context_observation_snapshot(
            &request,
            Some(&ContextObservation {
                used_tokens: 80_000,
                window_tokens: None,
                window_diagnostic: None,
                model: Some("claude-configured".to_string()),
            }),
            1,
        );

        assert_eq!(snapshot.status, ContextUsageStatus::Ready);
        assert_eq!(snapshot.used_tokens, Some(80_000));
        assert_eq!(snapshot.window_tokens, Some(1_000_000));
        assert_eq!(snapshot.window_source.as_deref(), Some("provider-model"));
        assert_eq!(snapshot.usage_source.as_deref(), Some("pi-jsonl"));
    }

    #[test]
    fn pi_context_reports_unknown_window_without_provider_match() {
        let service = provider_aware_service(None);
        let request = context_request("pi", Some("missing-pi-model"));
        let snapshot = service.context_observation_snapshot(
            &request,
            Some(&ContextObservation {
                used_tokens: 42_000,
                window_tokens: None,
                window_diagnostic: None,
                model: Some("missing-pi-model".to_string()),
            }),
            1,
        );

        assert_eq!(snapshot.status, ContextUsageStatus::Ready);
        assert_eq!(snapshot.used_tokens, Some(42_000));
        assert_eq!(snapshot.window_tokens, None);
        assert_eq!(snapshot.window_source.as_deref(), Some("unknown"));
        assert_eq!(snapshot.diagnostic_code.as_deref(), Some("WINDOW_UNKNOWN"));
        assert_eq!(snapshot.usage_source.as_deref(), Some("pi-jsonl"));
    }

    #[test]
    fn claude_context_falls_back_to_1m_when_no_provider_or_observed_model_match() {
        // 配置里没有任何 model 能 hit（包括 observed_model 也不命中），但 launch
        // 注入了 provider_service —— 此时 claude 必须走 1M 兜底而不是 WINDOW_UNKNOWN。
        // 验证 status=Ready、window_tokens=1M、window_source=default-fallback:1m，
        // 且 percentage 按 used/window 算出。
        let db = Arc::new(Database::new_in_memory().expect("in-memory db"));
        let history = Arc::new(LaunchHistoryService::new(Arc::new(HistoryRepository::new(
            db.clone(),
        ))));
        let usage_repo = Arc::new(UsageStatsRepository::new(db));
        let config_path = tempfile::tempdir().expect("provider temp dir");
        // provider 存在但没有任何 model 能跟 observed_model 匹配
        let provider = Provider {
            id: "provider".to_string(),
            name: "Provider".to_string(),
            provider_type: ProviderType::Anthropic,
            api_key: None,
            base_url: None,
            region: None,
            project_id: None,
            aws_profile: None,
            config_dir: None,
            models: vec![ProviderModel {
                id: "other-model".to_string(),
                label: None,
                default_effort: None,
                context_window_tokens: Some(100_000),
                context_size: None,
                hidden: false,
            }],
            default_model_id: Some("other-model".to_string()),
            codex_wire_api: None,
            is_default: true,
            ..Provider::default()
        };
        let config = ProviderConfig {
            schema_version: 0,
            providers: vec![provider],
            default_provider_ids: HashMap::new(),
            default_provider_ids_version: 2,
            default_is_system: false,
        };
        let path = config_path.path().join("providers.json");
        fs::write(
            &path,
            serde_json::to_string(&config).expect("provider json"),
        )
        .expect("write provider config");
        let providers = Arc::new(ProviderService::new(path));
        let service = UsageStatsService::new_with_provider(usage_repo, history, providers);

        let request = context_request("claude", Some("totally-unknown-model"));
        let snapshot = service.context_observation_snapshot(
            &request,
            Some(&ContextObservation {
                used_tokens: 250_000,
                window_tokens: None,
                window_diagnostic: None,
                model: Some("totally-unknown-model".to_string()),
            }),
            1,
        );

        assert_eq!(snapshot.status, ContextUsageStatus::Ready);
        assert_eq!(
            snapshot.window_tokens,
            Some(DEFAULT_CLAUDE_CONTEXT_TOKENS),
            "三层 lookup 全 miss 时 claude 必须走 1M 兜底而非 WINDOW_UNKNOWN"
        );
        assert_eq!(snapshot.effective_window_tokens, Some(1_000_000));
        assert_eq!(
            snapshot.window_source.as_deref(),
            Some("default-fallback:1m")
        );
        assert_eq!(snapshot.diagnostic_code, None);
        // 25% 占比
        assert_eq!(snapshot.used_percentage, Some(25));
    }

    #[test]
    fn codex_does_not_get_the_claude_default_fallback() {
        // 同一个 miss 场景换成 codex —— codex 需要 `effective = window - 12_000`，
        // 没有真实 window 不能硬编，必须仍走 WINDOW_UNKNOWN。
        let db = Arc::new(Database::new_in_memory().expect("in-memory db"));
        let history = Arc::new(LaunchHistoryService::new(Arc::new(HistoryRepository::new(
            db.clone(),
        ))));
        let usage_repo = Arc::new(UsageStatsRepository::new(db));
        let config_path = tempfile::tempdir().expect("provider temp dir");
        let provider = Provider {
            id: "provider".to_string(),
            name: "Provider".to_string(),
            provider_type: ProviderType::Anthropic,
            api_key: None,
            base_url: None,
            region: None,
            project_id: None,
            aws_profile: None,
            config_dir: None,
            models: vec![],
            default_model_id: None,
            codex_wire_api: None,
            is_default: true,
            ..Provider::default()
        };
        let config = ProviderConfig {
            schema_version: 0,
            providers: vec![provider],
            default_provider_ids: HashMap::new(),
            default_provider_ids_version: 2,
            default_is_system: false,
        };
        let path = config_path.path().join("providers.json");
        fs::write(
            &path,
            serde_json::to_string(&config).expect("provider json"),
        )
        .expect("write provider config");
        let providers = Arc::new(ProviderService::new(path));
        let service = UsageStatsService::new_with_provider(usage_repo, history, providers);

        let request = context_request("codex", None);
        let snapshot = service.context_observation_snapshot(
            &request,
            Some(&ContextObservation {
                used_tokens: 50_000,
                window_tokens: None,
                window_diagnostic: None,
                model: Some("totally-unknown-model".to_string()),
            }),
            1,
        );

        assert_eq!(
            snapshot.window_tokens, None,
            "codex 三层 miss 不能套用 claude 的 1M 兜底"
        );
        assert_eq!(snapshot.diagnostic_code.as_deref(), Some("WINDOW_UNKNOWN"));
    }

    #[test]
    fn context_uses_observed_model_suffix_when_no_provider_match() {
        // Claude Code 启动后观察到的 model 字段是 `ANTHROPIC_MODEL` 拼后缀的形式——
        // 例如 `MiniMax-M3-highspeed[1m]`。observed_model 命中后**第一层**就反解出
        // token 数，不走 Provider DB lookup——与 ccpanel `parse_context_window_from_model`
        // 对齐。
        let service = provider_aware_service(None);
        let request = context_request("claude", None);
        let snapshot = service.context_observation_snapshot(
            &request,
            Some(&ContextObservation {
                used_tokens: 200_000,
                window_tokens: None,
                window_diagnostic: None,
                model: Some("MiniMax-M3-highspeed[1m]".to_string()),
            }),
            1,
        );

        assert_eq!(snapshot.window_tokens, Some(1_000_000));
        assert_eq!(snapshot.effective_window_tokens, Some(1_000_000));
        assert_eq!(snapshot.used_percentage, Some(20));
        assert_eq!(
            snapshot.window_source.as_deref(),
            Some("provider-model"),
            "observed suffix 反解命中归类为 provider-model（与 ccpanel 一致）"
        );
        assert_eq!(snapshot.diagnostic_code, None);
    }

    #[test]
    fn context_without_window_is_ready_with_raw_usage_and_unknown_diagnostic() {
        let db = Arc::new(Database::new_in_memory().expect("in-memory db"));
        let history = Arc::new(LaunchHistoryService::new(Arc::new(HistoryRepository::new(
            db.clone(),
        ))));
        let service = UsageStatsService::new(Arc::new(UsageStatsRepository::new(db)), history);
        let request = context_request("claude", None);
        let snapshot = service.context_observation_snapshot(
            &request,
            Some(&ContextObservation {
                used_tokens: 81_234,
                window_tokens: None,
                window_diagnostic: None,
                model: None,
            }),
            1,
        );

        assert_eq!(snapshot.status, ContextUsageStatus::Ready);
        assert_eq!(snapshot.used_tokens, Some(81_234));
        assert_eq!(snapshot.effective_used_tokens, Some(81_234));
        assert_eq!(snapshot.window_tokens, None);
        assert_eq!(snapshot.used_percentage, None);
        assert_eq!(snapshot.window_source.as_deref(), Some("unknown"));
        assert_eq!(snapshot.diagnostic_code.as_deref(), Some("WINDOW_UNKNOWN"));
    }

    #[test]
    fn wsl_home_resolution_preserves_the_user_segment() {
        let path = wsl_home_from_cwd(
            "Ubuntu-24.04",
            "//wsl.localhost/Ubuntu-24.04/home/Alice/project",
        )
        .expect("wsl home");
        assert!(path.to_string_lossy().contains("home\\Alice"));
    }

    fn native() -> RootContext {
        RootContext::for_home(std::path::Path::new("/nowhere/home"))
    }

    #[test]
    fn collect_scan_roots_windows_only() {
        let roots = collect_scan_roots(&native(), &[], true);

        assert!(roots.len() >= 2);
        assert!(roots.iter().any(|root| root.scanner.label() == "claude"));
        assert!(roots.iter().any(|root| root.scanner.label() == "codex"));
        assert!(roots.iter().any(|root| root.scanner.label() == "pi"));
        assert!(roots.iter().all(|root| root.origin == ScanOrigin::Native));
    }

    #[test]
    fn collect_scan_roots_with_wsl() {
        let roots = collect_scan_roots(
            &native(),
            &[
                wsl_distro("Ubuntu", WslDistroState::Running, Some("alice")),
                wsl_distro("NoUser", WslDistroState::Running, None),
            ],
            true,
        );

        assert!(roots.len() >= 4);
        let wsl_roots = roots
            .iter()
            .filter(|root| matches!(root.origin, ScanOrigin::Wsl { .. }))
            .collect::<Vec<_>>();
        assert_eq!(wsl_roots.len(), 8);
        assert!(wsl_roots.iter().any(|root| {
            let path = root.path.to_string_lossy().replace('\\', "/");
            root.scanner.label() == "claude"
                && path.contains("//wsl$/Ubuntu/home/alice")
                && path.contains(".claude/projects")
        }));
        assert!(wsl_roots.iter().any(|root| {
            let path = root.path.to_string_lossy().replace('\\', "/");
            root.scanner.label() == "codex"
                && path.contains("//wsl$/Ubuntu/home/alice")
                && path.contains(".codex/sessions")
        }));
        assert!(wsl_roots.iter().any(|root| {
            let path = root.path.to_string_lossy().replace('\\', "/");
            root.scanner.label() == "pi"
                && path.contains("//wsl$/Ubuntu/home/alice")
                && path.contains(".pi/agent/sessions")
        }));
        assert!(wsl_roots.iter().any(|root| {
            let path = root.path.to_string_lossy().replace('\\', "/");
            root.scanner.label() == "omp"
                && path.contains("//wsl$/Ubuntu/home/alice")
                && path.contains(".omp/agent/sessions")
        }));
    }

    #[test]
    fn collect_scan_roots_skips_stopped() {
        let roots = collect_scan_roots(
            &native(),
            &[wsl_distro("Ubuntu", WslDistroState::Stopped, Some("alice"))],
            true,
        );

        assert!(roots.len() >= 2);
        assert!(roots.iter().all(|root| root.origin == ScanOrigin::Native));
    }

    #[test]
    fn collect_scan_roots_skips_wsl_when_vm_not_running() {
        // 缓存仍标 Running（最长 50 分钟 stale），但 VM 已被关掉：
        // 必须忽略 WSL 根，否则 \\wsl$ 访问会把 distro 重新唤醒。
        let roots = collect_scan_roots(
            &native(),
            &[wsl_distro("Ubuntu", WslDistroState::Running, Some("alice"))],
            false,
        );

        assert!(roots.len() >= 2);
        assert!(roots.iter().all(|root| root.origin == ScanOrigin::Native));
    }

    /// 登录账号目录并进用量扫描：各 CLI 取各自的会话目录，没有目录的不加，不重复加。
    #[test]
    fn login_account_dirs_are_added_to_usage_scan_roots() {
        use crate::models::provider::{AccountKind, Provider, ProviderAccount, ProviderType};
        let temp = tempfile::tempdir().unwrap();
        let account = |cli: &str, provider_type: ProviderType| {
            let dir = temp.path().join(format!("{cli}-acct"));
            fs::create_dir_all(dir.join("projects")).unwrap();
            fs::create_dir_all(dir.join("sessions")).unwrap();
            fs::create_dir_all(dir.join(".gemini")).unwrap();
            Provider {
                id: format!("p-{cli}"),
                provider_type,
                accounts: vec![
                    ProviderAccount {
                        id: "key".to_string(),
                        ..ProviderAccount::default()
                    },
                    ProviderAccount {
                        id: format!("{cli}-acct"),
                        kind: AccountKind::Login,
                        cli_tool: Some(cli.to_string()),
                        config_dir: Some(dir.to_string_lossy().into_owned()),
                        ..ProviderAccount::default()
                    },
                ],
                ..Provider::default()
            }
        };
        let providers = vec![
            account("claude", ProviderType::Anthropic),
            account("codex", ProviderType::OpenAI),
            account("gemini", ProviderType::Gemini),
            account("grok", ProviderType::Grok),
            account("antigravity", ProviderType::Gemini),
        ];

        // 同一个账号出现两次不会重复。
        let twice = [providers.clone(), providers].concat();
        let ctx = RootContext::for_home(temp.path()).with_providers(&twice);
        let roots = collect_scan_roots(&ctx, &[], false);

        let found: Vec<(&str, std::path::PathBuf)> = roots
            .iter()
            .filter(|root| root.path.to_string_lossy().contains("-acct"))
            .map(|root| (root.scanner.label(), root.path.clone()))
            .collect();
        assert_eq!(
            found,
            vec![
                ("claude", temp.path().join("claude-acct").join("projects")),
                ("codex", temp.path().join("codex-acct").join("sessions")),
                ("gemini", temp.path().join("gemini-acct").join(".gemini")),
                // Grok 的 archived_sessions 不存在，不加；Antigravity 没有用量解析器。
                ("grokbuild", temp.path().join("grok-acct").join("sessions")),
            ]
        );
    }
}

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
