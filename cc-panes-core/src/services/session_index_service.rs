use super::session_index_roots::{
    collect_scan_roots, match_registered_project, normalize_path, path_name, registered_projects,
    RegisteredProject, ScanRoot,
};
use crate::models::{
    ParsedSessionTranscript, SessionIndexEntry, SessionIndexQuery, SessionIndexScanReport,
    SessionIndexScope, WslDistro,
};
use crate::repository::{LaunchRecord, SessionIndexRepository};
use crate::services::cli_sessions::{collect_jsonl_files, store, stores, IndexReader, RootContext};
use crate::services::login_account::{login_account_roots, LoginAccountRoot};
use crate::services::{LaunchHistoryService, ProviderService, SettingsService, WorkspaceService};
use crate::utils::{error::AppError, AppResult};
use chrono::{DateTime, Utc};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};
use tokio::time::sleep;
use tracing::{debug, info, warn};

const SESSION_SCAN_INTERVAL_SECS: u64 = 300;
// 3：解析 CLI 自带标题（title 列），老索引需全量重扫。
const SESSION_INDEX_ALGO_VERSION: u64 = 3;
const PI_RESUME_MATCH_WINDOW_SECS: i64 = 120;

#[derive(Debug)]
struct SessionIdentity {
    project_path_norm: String,
    project_name: String,
    workspace_name: Option<String>,
    wsl_distro: Option<String>,
}

pub struct SessionIndexService {
    repo: Arc<SessionIndexRepository>,
    launch_history: Arc<LaunchHistoryService>,
    workspace_service: Arc<WorkspaceService>,
    settings: Option<Arc<SettingsService>>,
    wsl_distros: Mutex<Vec<WslDistro>>,
    background_started: AtomicBool,
    scan_running: AtomicBool,
    last_scan_report: Mutex<SessionIndexScanReport>,
    /// 已落库的学习根目录（避免每条 hook 都查库）。
    learned_cache: Mutex<std::collections::HashSet<String>>,
    /// 供应商服务：登录账号各有自己的目录，扫描时要并进去，列出时要标出属于哪个账号。
    providers: Mutex<Option<Arc<ProviderService>>>,
    /// 后台扫描每轮写库前问一次（docs/123 S2b）；桌面不设置，恒放行。
    background_write_gate: crate::services::BackgroundWriteGate,
}

impl SessionIndexService {
    pub fn new(
        repo: Arc<SessionIndexRepository>,
        launch_history: Arc<LaunchHistoryService>,
        workspace_service: Arc<WorkspaceService>,
    ) -> Self {
        Self {
            repo,
            launch_history,
            workspace_service,
            settings: None,
            wsl_distros: Mutex::new(Vec::new()),
            background_started: AtomicBool::new(false),
            scan_running: AtomicBool::new(false),
            last_scan_report: Mutex::new(SessionIndexScanReport::default()),
            learned_cache: Mutex::new(Default::default()),
            providers: Mutex::new(None),
            background_write_gate: Default::default(),
        }
    }

    /// 后台写库的许可（docs/123 S2b）：扫描每次写库前取一个，取不到（`None`）就整轮停下。
    /// 桌面不调用，恒放行。
    pub fn set_background_write_gate(
        &self,
        gate: impl Fn() -> Option<crate::services::BackgroundWritePermit> + Send + Sync + 'static,
    ) {
        self.background_write_gate.set(gate);
    }

    /// 接上供应商服务：之后的扫描会覆盖各登录账号的目录，列出的条目带账号归属。
    pub fn set_provider_service(&self, providers: Arc<ProviderService>) {
        if let Ok(mut slot) = self.providers.lock() {
            *slot = Some(providers);
        }
    }

    fn provider_list(&self) -> Vec<crate::models::provider::Provider> {
        let providers = self.providers.lock().ok().and_then(|slot| slot.clone());
        providers
            .map(|providers| providers.list_providers())
            .unwrap_or_default()
    }

    /// 各登录账号的转录目录（Claude 的 `projects`、Codex 的 `sessions`）。
    fn login_account_roots(&self) -> Vec<LoginAccountRoot> {
        login_account_roots(&self.provider_list())
    }

    fn account_dirs_of(&self, cli_tool: &str) -> Vec<PathBuf> {
        self.login_account_roots()
            .into_iter()
            .filter(|root| root.cli_tool == cli_tool)
            .map(|root| root.dir)
            .collect()
    }

    /// 按转录文件路径标出条目属于哪个登录账号。账号被删后目录还在的会话不再带归属。
    fn annotate_accounts(&self, entries: &mut [SessionIndexEntry]) {
        let roots = self.login_account_roots();
        if roots.is_empty() {
            return;
        }
        for entry in entries.iter_mut() {
            let path = Path::new(&entry.file_path);
            if let Some(root) = roots.iter().find(|root| {
                root.cli_tool == entry.cli_tool && path.starts_with(&root.transcript_dir)
            }) {
                entry.provider_id = Some(root.provider_id.clone());
                entry.provider_account_id = Some(root.account_id.clone());
                entry.provider_account_name = Some(root.account_name.clone());
            }
        }
    }

    pub fn new_with_settings(
        repo: Arc<SessionIndexRepository>,
        launch_history: Arc<LaunchHistoryService>,
        workspace_service: Arc<WorkspaceService>,
        settings: Arc<SettingsService>,
    ) -> Self {
        Self {
            settings: Some(settings),
            ..Self::new(repo, launch_history, workspace_service)
        }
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
                warn!(err = %error, "Session index background task requires Tokio");
                return;
            }
        };
        let service = self.clone();
        handle.spawn(async move {
            // 首扫不做 WSL discovery；空缓存确保不会访问 \\wsl$ 或唤醒 VM。
            service.clone().refresh_from_cache_logged().await;
            loop {
                sleep(Duration::from_secs(SESSION_SCAN_INTERVAL_SECS)).await;
                service.refresh_wsl_distros().await;
                service.clone().refresh_from_cache_logged().await;
            }
        });
    }

    pub fn list_sessions(&self, mut query: SessionIndexQuery) -> AppResult<Vec<SessionIndexEntry>> {
        if let SessionIndexScope::Project(path) = &mut query.scope {
            *path = normalize_path(path);
        }
        let mut entries = self
            .repo
            .list_sessions_indexed(&query)
            .map_err(AppError::from)?;
        self.annotate_accounts(&mut entries);
        Ok(entries)
    }

    /// 按会话 id（= 终端标签的 resumeId）精确取索引条目，只读库不读转录。
    pub fn lookup_sessions(&self, session_ids: &[String]) -> AppResult<Vec<SessionIndexEntry>> {
        let mut entries = self
            .repo
            .get_sessions_by_ids(session_ids)
            .map_err(AppError::from)?;
        self.annotate_accounts(&mut entries);
        Ok(entries)
    }

    pub async fn refresh_session_index(self: Arc<Self>) -> AppResult<SessionIndexScanReport> {
        self.refresh_wsl_distros().await;
        self.refresh_from_cache_async().await
    }

    /// hook 上报的 `transcript_path`：所在根目录若是第一次见，记下并在后台补扫一轮。
    /// 这样自定义 `CLAUDE_CONFIG_DIR` / 自定义 `CODEX_HOME` 都不用写死路径。
    pub fn learn_transcript_path(self: &Arc<Self>, transcript_path: &str) {
        let Some((cli_tool, root)) = root_of_transcript(Path::new(transcript_path.trim())) else {
            return;
        };
        let root_str = root.to_string_lossy().to_string();
        if let Ok(known) = self.learned_cache.lock() {
            if known.contains(&root_str) {
                return;
            }
        }
        let Some(permit) = self.background_write_gate.try_write() else {
            debug!(root = %root_str, "Learning transcript root deferred: database writes are paused");
            return;
        };
        let learned = self.repo.learn_root(cli_tool, &root_str);
        drop(permit);
        match learned {
            Ok(is_new) => {
                if let Ok(mut known) = self.learned_cache.lock() {
                    known.insert(root_str.clone());
                }
                if !is_new {
                    return;
                }
                info!(cli = cli_tool, root = %root_str, "Session index learned a transcript root");
                if let Ok(handle) = tokio::runtime::Handle::try_current() {
                    let service = self.clone();
                    handle.spawn(async move { service.refresh_from_cache_logged().await });
                }
            }
            Err(error) => warn!(err = %error, "Failed to record learned transcript root"),
        }
    }

    pub fn codex_rollout_exists(&self, session_id: &str, wsl_distro: Option<&str>) -> Option<bool> {
        // 会话可能在某个登录账号的 `CODEX_HOME` 里：那些目录也算。
        let account_homes = self.account_dirs_of("codex");
        crate::services::codex_rollout_exists_in(session_id, wsl_distro, &account_homes)
    }

    pub fn last_scan_report(&self) -> SessionIndexScanReport {
        self.last_scan_report
            .lock()
            .map(|report| report.clone())
            .unwrap_or_default()
    }

    fn refresh_from_cache(&self) -> AppResult<SessionIndexScanReport> {
        if self
            .scan_running
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return Ok(self.last_scan_report());
        }
        struct ScanGuard<'a>(&'a AtomicBool);
        impl Drop for ScanGuard<'_> {
            fn drop(&mut self) {
                self.0.store(false, Ordering::SeqCst);
            }
        }
        let _guard = ScanGuard(&self.scan_running);

        {
            let _permit = self
                .background_write_gate
                .try_write()
                .ok_or_else(|| AppError::from(crate::services::BACKGROUND_WRITES_PAUSED))?;
            self.repo
                .ensure_scan_algo_version(SESSION_INDEX_ALGO_VERSION)
                .map_err(AppError::from)?;
        }
        let report = self.scan_all().map_err(AppError::from)?;
        if let Ok(mut current) = self.last_scan_report.lock() {
            *current = report.clone();
        }
        Ok(report)
    }

    async fn refresh_from_cache_async(self: Arc<Self>) -> AppResult<SessionIndexScanReport> {
        tokio::task::spawn_blocking(move || self.refresh_from_cache())
            .await
            .map_err(|error| AppError::from(error.to_string()))?
    }

    async fn refresh_from_cache_logged(self: Arc<Self>) {
        if !self.background_write_gate.allows_writes() {
            debug!("Session index background scan skipped: database writes are paused");
            return;
        }
        match self.refresh_from_cache_async().await {
            Ok(report) => info!(
                roots = report.roots_scanned,
                seen = report.files_seen,
                parsed = report.files_parsed,
                skipped = report.files_skipped,
                bytes = report.bytes_read,
                "Session index refresh completed"
            ),
            Err(error) => warn!(err = %error, "Session index refresh failed"),
        }
    }

    async fn refresh_wsl_distros(&self) {
        #[cfg(target_os = "windows")]
        {
            if !self.wsl_scan_allowed() {
                if let Ok(mut cache) = self.wsl_distros.lock() {
                    cache.clear();
                }
                return;
            }
            match crate::services::wsl_discovery_service::discover(&[]).await {
                Ok(distros) => {
                    if let Ok(mut cache) = self.wsl_distros.lock() {
                        *cache = distros;
                    }
                }
                Err(error) => warn!(err = %error, "Failed to discover WSL for session index"),
            }
        }
        #[cfg(not(target_os = "windows"))]
        if let Ok(mut cache) = self.wsl_distros.lock() {
            cache.clear();
        }
    }

    fn wsl_scan_allowed(&self) -> bool {
        let disabled = self
            .settings
            .as_ref()
            .is_some_and(|settings| settings.get_settings().general.disable_wsl_usage_scan);
        !disabled && crate::services::wsl_discovery_service::is_wsl_vm_running()
    }

    fn scan_all(&self) -> Result<SessionIndexScanReport, String> {
        let cached_distros = self
            .wsl_distros
            .lock()
            .map_err(|_| "Session index WSL cache lock poisoned".to_string())?
            .clone();
        let extra_account_dirs = self
            .settings
            .as_ref()
            .map(|settings| settings.get_settings().account_dirs)
            .unwrap_or_default();
        let roots = collect_scan_roots(
            &RootContext::from_process()
                .with_providers(&self.provider_list())
                .with_extra_account_dirs(extra_account_dirs),
            self.repo.learned_roots().unwrap_or_default(),
            &cached_distros,
            self.wsl_scan_allowed(),
        );
        self.scan_roots(roots)
    }

    fn scan_roots(&self, roots: Vec<ScanRoot>) -> Result<SessionIndexScanReport, String> {
        let registered = registered_projects(&self.workspace_service);
        // Pi has no deterministic PTY hook. Load the launch candidates once
        // for this refresh instead of issuing a full history query per JSONL.
        let mut pi_launch_records = self.pi_launch_records();
        let mut report = SessionIndexScanReport::default();
        for root in roots {
            report.roots_scanned += 1;
            let thread_names = index_reader(root.cli_tool)
                .map(|reader| reader.thread_names(&root.path))
                .unwrap_or_default();
            for path in collect_jsonl_files(&root.path) {
                report.files_seen += 1;
                if let Err(error) = self.scan_file_with_pi_launch_records(
                    &root,
                    &path,
                    &registered,
                    &mut report,
                    &mut pi_launch_records,
                    &thread_names,
                ) {
                    if error == crate::services::BACKGROUND_WRITES_PAUSED {
                        // 写库暂停（随附 web 的库变只读）：整轮停下，报告不更新。
                        return Err(error);
                    }
                    warn!(path = %path.display(), err = %error, "Failed to index session transcript");
                }
            }
        }
        Ok(report)
    }

    #[cfg(test)]
    fn scan_file(
        &self,
        root: &ScanRoot,
        path: &Path,
        registered: &[RegisteredProject],
        report: &mut SessionIndexScanReport,
    ) -> Result<(), String> {
        let mut pi_launch_records = self.pi_launch_records();
        self.scan_file_with_pi_launch_records(
            root,
            path,
            registered,
            report,
            &mut pi_launch_records,
            &HashMap::new(),
        )
    }

    fn scan_file_with_pi_launch_records(
        &self,
        root: &ScanRoot,
        path: &Path,
        registered: &[RegisteredProject],
        report: &mut SessionIndexScanReport,
        pi_launch_records: &mut [LaunchRecord],
        thread_names: &HashMap<String, String>,
    ) -> Result<(), String> {
        let metadata = fs::metadata(path).map_err(|error| error.to_string())?;
        let mtime_ms = modified_mtime_ms(&metadata);
        let size = metadata.len();
        let file_path = path.to_string_lossy().to_string();
        let scan_state = self.repo.get_scan_state(&file_path)?;
        if should_skip_file(
            scan_state.map(|state| (state.mtime_ms, state.size)),
            mtime_ms,
            size,
        ) {
            report.files_skipped += 1;
            return Ok(());
        }

        let reader = index_reader(root.cli_tool)?;
        let mut parsed = reader.parse(path)?;
        if parsed.title.is_empty() {
            if let Some(name) = thread_names.get(&parsed.session_id) {
                parsed.title = name.clone();
            }
        }
        // 每次写库各取一个短许可（docs/123 S2b 第二轮 HIGH）：Pi / OMP 的绑定写的是持久的
        // 启动历史，不是可重建的缓存；取不到就整轮停下。读日志、解析不持许可。
        let paused = || crate::services::BACKGROUND_WRITES_PAUSED.to_string();
        {
            let _permit = self.background_write_gate.try_write().ok_or_else(paused)?;
            if reader.binds_launch_from_file() {
                self.backfill_pi_resume_session(root, &parsed, pi_launch_records);
            }
        }
        if self.newer_copy_is_indexed(&parsed.session_id, &file_path, mtime_ms) {
            let _permit = self.background_write_gate.try_write().ok_or_else(paused)?;
            self.repo.upsert_scan_state(&file_path, mtime_ms, size)?;
            report.files_parsed += 1;
            report.bytes_read += parsed.bytes_read;
            return Ok(());
        }
        let identity = self.resolve_identity(&parsed.session_id, &parsed.cwd, registered, root);
        if parsed.cwd.is_empty() {
            parsed.cwd = identity.project_path_norm.clone();
        }
        let _permit = self.background_write_gate.try_write().ok_or_else(paused)?;
        self.repo.upsert_session(&SessionIndexEntry {
            session_id: parsed.session_id,
            cli_tool: root.cli_tool.to_string(),
            file_path: file_path.clone(),
            cwd: parsed.cwd,
            project_path_norm: identity.project_path_norm,
            project_name: identity.project_name,
            workspace_name: identity.workspace_name,
            first_prompt: parsed.first_prompt,
            title: parsed.title,
            last_summary: parsed.last_summary,
            message_count: parsed.message_count,
            mtime_ms,
            size,
            source: root.source.to_string(),
            wsl_distro: identity.wsl_distro,
            updated_at: Utc::now().to_rfc3339(),
            // 账号归属按文件路径在读取时算（见 `annotate_accounts`），不入库。
            provider_id: None,
            provider_account_id: None,
            provider_account_name: None,
        })?;
        self.repo.upsert_scan_state(&file_path, mtime_ms, size)?;
        report.files_parsed += 1;
        report.bytes_read += parsed.bytes_read;
        Ok(())
    }

    /// 切换账号会把同一会话的记录复制到另一个账号目录：索引一个会话只有一行，
    /// 已登记的那份还在而且更新时，不让旧副本盖掉它。
    fn newer_copy_is_indexed(&self, session_id: &str, file_path: &str, mtime_ms: i64) -> bool {
        self.repo
            .get_sessions_by_ids(&[session_id.to_string()])
            .unwrap_or_default()
            .iter()
            .any(|entry| {
                entry.file_path != file_path
                    && entry.mtime_ms > mtime_ms
                    && Path::new(&entry.file_path).is_file()
            })
    }

    fn pi_launch_records(&self) -> Vec<LaunchRecord> {
        self.launch_history.list(2_000).unwrap_or_else(|error| {
            warn!(err = %error, "Failed to list launch history for Pi session binding");
            Vec::new()
        })
    }

    /// Bind a Pi session file to a launch record only when every available
    /// identity dimension yields one and only one candidate. Pi does not emit
    /// the deterministic PTY hook event used by Claude/Codex, so filename
    /// matching is deliberately never a fallback here.
    fn backfill_pi_resume_session(
        &self,
        root: &ScanRoot,
        parsed: &ParsedSessionTranscript,
        launch_records: &mut [LaunchRecord],
    ) {
        let Some(header_timestamp) = parsed.header_timestamp.as_deref() else {
            return;
        };
        let Some(header_time) = parse_rfc3339_utc(header_timestamp) else {
            return;
        };
        let cwd_norm = normalize_path(&parsed.cwd);
        if cwd_norm.is_empty() {
            return;
        }
        let runtime_kind = if root.source == "wsl" { "wsl" } else { "local" };
        let candidates = launch_records
            .iter()
            .enumerate()
            .filter(|record| {
                let record = record.1;
                // Bind only within the same CLI: a pi session file must never
                // attach to an omp launch record even though they share a
                // transcript format.
                record.cli_tool == root.cli_tool
                    && record.resume_session_id.is_none()
                    && record.pty_session_id.is_some()
                    && record.runtime_kind.eq_ignore_ascii_case(runtime_kind)
                    && same_wsl_distro(record.wsl_distro.as_deref(), root.wsl_distro.as_deref())
                    && launch_record_matches_cwd(record, &cwd_norm)
                    && launch_time_matches(header_time, &record.launched_at)
            })
            .collect::<Vec<_>>();
        if candidates.len() != 1 {
            return;
        }
        let record_index = candidates[0].0;
        let Some(pty_session_id) = launch_records[record_index].pty_session_id.as_deref() else {
            return;
        };
        let pty_session_id = pty_session_id.to_string();

        // A session id may already have been bound by a concurrent scan or a
        // future Pi hook. Never move it across PTYs.
        match self
            .launch_history
            .find_by_resume_session_id(&parsed.session_id)
        {
            Ok(Some(existing))
                if existing.pty_session_id.as_deref() != Some(pty_session_id.as_str()) =>
            {
                return;
            }
            Ok(_) => {}
            Err(error) => {
                warn!(
                    session_id = %parsed.session_id,
                    err = %error,
                    "Failed to check existing Pi resume binding"
                );
                return;
            }
        }

        match self
            .launch_history
            .update_resume_session_with_source_by_pty_with_result(
                &pty_session_id,
                &parsed.session_id,
                "pi-session-file",
            ) {
            Ok(Some(selected)) => {
                let did_bind = selected.resume_session_id == parsed.session_id;
                let record = &mut launch_records[record_index];
                record.resume_session_id = Some(selected.resume_session_id.clone());
                record.resume_source = selected.resume_source.clone();
                if did_bind {
                    info!(
                        session_id = %parsed.session_id,
                        pty_session_id,
                        record_id = selected.record_id,
                        "Bound Pi session file to launch history"
                    );
                }
            }
            Ok(None) => {}
            Err(error) => warn!(
                session_id = %parsed.session_id,
                pty_session_id,
                err = %error,
                "Failed to bind Pi session file to launch history"
            ),
        }
    }

    fn resolve_identity(
        &self,
        session_id: &str,
        cwd: &str,
        registered: &[RegisteredProject],
        root: &ScanRoot,
    ) -> SessionIdentity {
        if let Ok(Some(record)) = self.launch_history.find_by_resume_session_id(session_id) {
            return SessionIdentity {
                project_path_norm: normalize_path(&record.project_path),
                project_name: record.project_name,
                workspace_name: record.workspace_name,
                wsl_distro: record.wsl_distro.or_else(|| root.wsl_distro.clone()),
            };
        }

        let cwd_norm = normalize_path(cwd);
        if let Some(project) = match_registered_project(&cwd_norm, registered, root) {
            return SessionIdentity {
                project_path_norm: project.project_path_norm.clone(),
                project_name: project.project_name.clone(),
                workspace_name: Some(project.workspace_name.clone()),
                wsl_distro: root
                    .wsl_distro
                    .clone()
                    .or_else(|| project.wsl_distro.clone()),
            };
        }
        SessionIdentity {
            project_path_norm: cwd_norm,
            project_name: path_name(cwd),
            workspace_name: None,
            wsl_distro: root.wsl_distro.clone(),
        }
    }
}

pub(super) fn index_reader(cli_tool: &str) -> Result<&'static dyn IndexReader, String> {
    store(cli_tool)
        .and_then(|store| store.index_reader())
        .ok_or_else(|| format!("Unsupported session CLI: {cli_tool}"))
}

/// 从一条转录文件路径反推它属于哪个 CLI、根目录在哪。不猜具体来源（自定义
/// `CLAUDE_CONFIG_DIR`、账号切换器……），hook 报了就记下来，之后的扫描一并覆盖。
pub(super) fn root_of_transcript(path: &Path) -> Option<(&'static str, PathBuf)> {
    if path.extension().and_then(|ext| ext.to_str()) != Some("jsonl") {
        return None;
    }
    stores().find_map(|store| {
        let root = store.index_reader()?.root_of_transcript(path)?;
        Some((store.id(), root))
    })
}

fn parse_rfc3339_utc(timestamp: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(timestamp)
        .ok()
        .map(|value| value.with_timezone(&Utc))
}

fn launch_time_matches(header_time: DateTime<Utc>, launched_at: &str) -> bool {
    parse_rfc3339_utc(launched_at).is_some_and(|launch_time| {
        header_time
            .signed_duration_since(launch_time)
            .num_seconds()
            .abs()
            <= PI_RESUME_MATCH_WINDOW_SECS
    })
}

fn same_wsl_distro(record: Option<&str>, root: Option<&str>) -> bool {
    match (record, root) {
        (None, None) => true,
        (Some(record), Some(root)) => record.trim().eq_ignore_ascii_case(root.trim()),
        _ => false,
    }
}

fn launch_record_matches_cwd(record: &crate::repository::LaunchRecord, cwd_norm: &str) -> bool {
    [
        record.launch_cwd.as_deref(),
        record.workspace_path.as_deref(),
        Some(record.project_path.as_str()),
    ]
    .into_iter()
    .flatten()
    .map(normalize_path)
    .any(|candidate| !candidate.is_empty() && candidate == cwd_norm)
}

fn modified_mtime_ms(metadata: &fs::Metadata) -> i64 {
    metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(SystemTime::UNIX_EPOCH).ok())
        .map(|duration| duration.as_millis().min(i64::MAX as u128) as i64)
        .unwrap_or(0)
}

fn should_skip_file(state: Option<(i64, u64)>, mtime_ms: i64, size: u64) -> bool {
    state.is_some_and(|state| state == (mtime_ms, size))
}

#[cfg(test)]
mod tests {
    use super::{
        collect_scan_roots, index_reader, root_of_transcript, should_skip_file, RootContext,
        ScanRoot, SessionIndexQuery, SessionIndexScanReport, SessionIndexService,
    };
    use crate::repository::{Database, HistoryRepository, SessionIndexRepository};
    use crate::services::{LaunchHistoryService, WorkspaceService};
    use chrono::Utc;
    use std::fs;
    use std::path::Path;
    use std::sync::Arc;
    use tempfile::tempdir;

    #[test]
    fn parses_claude_fixture_message_count_cwd_prompts_and_last_summary() {
        let dir = tempdir().expect("temp dir");
        let path = dir.path().join("claude-session.jsonl");
        fs::write(
            &path,
            include_str!("../../tests/fixtures/session_index/claude.jsonl"),
        )
        .expect("write fixture");

        let parsed = index_reader("claude")
            .unwrap()
            .parse(&path)
            .expect("parse claude");
        assert_eq!(parsed.session_id, "claude-session");
        assert_eq!(parsed.cwd, "/workspace/alpha");
        assert_eq!(parsed.first_prompt, "Investigate the session index");
        assert_eq!(parsed.last_summary, "The indexed result is ready");
        assert_eq!(parsed.message_count, 4);
    }

    #[test]
    fn parses_codex_fixture_message_count_meta_and_last_summary() {
        let dir = tempdir().expect("temp dir");
        let path = dir.path().join("rollout-session.jsonl");
        fs::write(
            &path,
            include_str!("../../tests/fixtures/session_index/codex.jsonl"),
        )
        .expect("write fixture");

        let parsed = index_reader("codex")
            .unwrap()
            .parse(&path)
            .expect("parse codex");
        assert_eq!(parsed.session_id, "019f9550-2ba8-72e0-bb93-a41016243883");
        assert_eq!(parsed.cwd, "/workspace/beta");
        assert_eq!(parsed.first_prompt, "Build the indexed history view");
        assert_eq!(parsed.last_summary, "Session history is complete");
        assert_eq!(parsed.message_count, 4);
    }

    #[test]
    fn parses_pi_fixture_from_active_tree_branch() {
        let dir = tempdir().expect("temp dir");
        let path = dir.path().join("unrelated-name.jsonl");
        fs::write(
            &path,
            include_str!("../../tests/fixtures/session_index/pi.jsonl"),
        )
        .expect("write fixture");

        let parsed = index_reader("pi").unwrap().parse(&path).expect("parse Pi");
        assert_eq!(parsed.session_id, "pi-session-2026-08-18");
        assert_eq!(parsed.cwd, "/workspace/pi");
        assert_eq!(
            parsed.header_timestamp.as_deref(),
            Some("2026-08-18T00:00:00.000Z")
        );
        assert_eq!(parsed.first_prompt, "Build the Pi session index");
        assert_eq!(parsed.last_summary, "Current branch summary is ready");
        assert_eq!(parsed.message_count, 6);
    }

    #[test]
    fn unchanged_mtime_and_size_skip_body_io() {
        assert!(should_skip_file(Some((123, 456)), 123, 456));
        assert!(!should_skip_file(Some((123, 456)), 124, 456));
        assert!(!should_skip_file(Some((123, 456)), 123, 457));
        assert!(!should_skip_file(None, 123, 456));
    }

    #[test]
    fn second_scan_of_unchanged_file_reads_zero_transcript_bytes() {
        let dir = tempdir().expect("temp dir");
        let path = dir.path().join("claude-session.jsonl");
        fs::write(
            &path,
            include_str!("../../tests/fixtures/session_index/claude.jsonl"),
        )
        .expect("write fixture");
        let db = Arc::new(Database::new_in_memory().expect("db"));
        let repo = Arc::new(SessionIndexRepository::new(db.clone()));
        let service = SessionIndexService::new(
            repo,
            Arc::new(LaunchHistoryService::new(Arc::new(HistoryRepository::new(
                db,
            )))),
            Arc::new(WorkspaceService::new(dir.path().join("workspaces"))),
        );
        let root = ScanRoot {
            cli_tool: "claude",
            path: dir.path().to_path_buf(),
            source: "local",
            wsl_distro: None,
            wsl_default_distro: false,
        };

        let mut first = SessionIndexScanReport::default();
        service
            .scan_file(&root, &path, &[], &mut first)
            .expect("first scan");
        assert_eq!(first.files_parsed, 1);
        assert!(first.bytes_read > 0);

        let mut second = SessionIndexScanReport::default();
        service
            .scan_file(&root, &path, &[], &mut second)
            .expect("second scan");
        assert_eq!(second.files_skipped, 1);
        assert_eq!(second.files_parsed, 0);
        assert_eq!(second.bytes_read, 0);
    }

    /// 登录账号目录里的会话也被扫到，列出来的条目能看出属于哪个账号；
    /// 默认目录里的会话不带账号归属。
    #[test]
    fn login_account_dirs_are_scanned_and_entries_carry_their_account() {
        use crate::models::provider::{AccountKind, Provider, ProviderAccount, ProviderType};
        use crate::services::ProviderService;

        let dir = tempdir().expect("temp dir");
        let base = fs::canonicalize(dir.path()).expect("canonical temp dir");
        let account_dir = base.join("login-accounts").join("claude-abc123");
        let account_file = account_dir
            .join("projects")
            .join("-workspace-app")
            .join("account-session.jsonl");
        let default_file = base
            .join("default")
            .join("projects")
            .join("-workspace-app")
            .join("default-session.jsonl");
        let fixture = include_str!("../../tests/fixtures/session_index/claude.jsonl");
        // 会话 id 取自文件名：两个目录里各放一条会话。
        for path in [&account_file, &default_file] {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, fixture).unwrap();
        }

        let providers = Arc::new(ProviderService::new(base.join("providers.json")));
        providers
            .add_provider(Provider {
                id: "anthropic".to_string(),
                name: "Anthropic".to_string(),
                provider_type: ProviderType::Anthropic,
                accounts: vec![
                    ProviderAccount {
                        id: "default".to_string(),
                        name: "默认".to_string(),
                        secret: Some("sk-test".to_string()),
                        ..ProviderAccount::default()
                    },
                    ProviderAccount {
                        id: "claude-abc123".to_string(),
                        name: "个人号".to_string(),
                        kind: AccountKind::Login,
                        cli_tool: Some("claude".to_string()),
                        config_dir: Some(account_dir.to_string_lossy().into_owned()),
                        ..ProviderAccount::default()
                    },
                ],
                ..Provider::default()
            })
            .expect("add provider");

        let db = Arc::new(Database::new_in_memory().expect("db"));
        let service = SessionIndexService::new(
            Arc::new(SessionIndexRepository::new(db.clone())),
            Arc::new(LaunchHistoryService::new(Arc::new(HistoryRepository::new(
                db,
            )))),
            Arc::new(WorkspaceService::new(base.join("workspaces"))),
        );
        // 没接供应商服务：没有账号目录。
        assert!(service.login_account_roots().is_empty());
        service.set_provider_service(providers);

        // 账号目录出现在扫描根里。
        let account_projects = account_dir.join("projects");
        let ctx = RootContext::for_home(&base).with_providers(&service.provider_list());
        let account_root = collect_scan_roots(&ctx, Vec::new(), &[], false)
            .into_iter()
            .find(|root| root.path == account_projects)
            .expect("the account dir is a scan root");
        assert_eq!(account_root.cli_tool, "claude");

        // 扫账号目录和（模拟的）默认目录各一个文件。
        let mut report = SessionIndexScanReport::default();
        service
            .scan_file(&account_root, &account_file, &[], &mut report)
            .expect("scan account transcript");
        let default_root = ScanRoot {
            cli_tool: "claude",
            path: base.join("default").join("projects"),
            source: "local",
            wsl_distro: None,
            wsl_default_distro: false,
        };
        service
            .scan_file(&default_root, &default_file, &[], &mut report)
            .expect("scan default transcript");
        assert_eq!(report.files_parsed, 2);

        let entries = service
            .list_sessions(SessionIndexQuery::default())
            .expect("list sessions");
        assert_eq!(entries.len(), 2);
        let in_account = entries
            .iter()
            .find(|entry| Path::new(&entry.file_path) == account_file)
            .expect("account session is indexed");
        assert_eq!(in_account.provider_id.as_deref(), Some("anthropic"));
        assert_eq!(
            in_account.provider_account_id.as_deref(),
            Some("claude-abc123")
        );
        assert_eq!(in_account.provider_account_name.as_deref(), Some("个人号"));
        let in_default = entries
            .iter()
            .find(|entry| Path::new(&entry.file_path) == default_file)
            .expect("default session is indexed");
        assert_eq!(in_default.provider_account_id, None);
        assert_eq!(in_default.provider_id, None);
    }

    #[test]
    fn transcript_paths_reveal_their_cli_and_root() {
        let root_of = |path: &str| root_of_transcript(Path::new(path));
        assert_eq!(
            root_of("/u/accounts/1/config/projects/-Users-x-repo/abc.jsonl"),
            Some(("claude", "/u/accounts/1/config/projects".into()))
        );
        assert_eq!(
            root_of("/u/.codex/sessions/2026/11/20/rollout-2026-11-20T01-02-03-abc.jsonl"),
            Some(("codex", "/u/.codex/sessions".into()))
        );
        assert_eq!(root_of("/tmp/a/b/c.jsonl"), None);
        assert_eq!(root_of("/u/projects/x/abc.json"), None);
    }

    /// 同一会话在两个账号目录各有一份：只算一条，用较新的那份，与扫描先后无关。
    /// 再扫一遍什么都不重读。
    #[test]
    fn copies_of_one_session_are_indexed_once_from_the_newest_file() {
        let dir = tempdir().expect("temp dir");
        let home = fs::canonicalize(dir.path()).unwrap();
        let fixture = include_str!("../../tests/fixtures/session_index/claude.jsonl");
        let file = |account: &str, age_secs: u64| {
            let path = home.join(format!(
                "accounts/{account}/config/projects/-workspace-app/same.jsonl"
            ));
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, fixture).unwrap();
            fs::File::options()
                .write(true)
                .open(&path)
                .unwrap()
                .set_modified(
                    std::time::SystemTime::now() - std::time::Duration::from_secs(age_secs),
                )
                .unwrap();
            path
        };
        let newest = file("a", 10);
        let stale = file("b", 1_000);
        let settings =
            crate::services::account_dirs::claude_settings(&["~/accounts/*/config"], None);
        let ctx = RootContext::for_home(&home).with_extra_account_dirs(settings);
        let roots = || collect_scan_roots(&ctx, Vec::new(), &[], false);
        let reversed = || roots().into_iter().rev().collect::<Vec<_>>();
        for order in [roots(), reversed()] {
            let db = Arc::new(Database::new_in_memory().expect("db"));
            let service = SessionIndexService::new(
                Arc::new(SessionIndexRepository::new(db.clone())),
                Arc::new(LaunchHistoryService::new(Arc::new(HistoryRepository::new(
                    db,
                )))),
                Arc::new(WorkspaceService::new(home.join("workspaces"))),
            );
            let report = service.scan_roots(order).expect("scan");
            assert_eq!((report.files_seen, report.files_parsed), (2, 2));
            let entries = service.list_sessions(SessionIndexQuery::default()).unwrap();
            assert_eq!(entries.len(), 1);
            assert_eq!(Path::new(&entries[0].file_path), newest);

            let again = service.scan_roots(roots()).expect("rescan");
            assert_eq!((again.files_parsed, again.files_skipped), (0, 2));
        }
        assert!(stale.is_file());
    }

    #[test]
    fn pi_scan_binds_a_unique_matching_launch_record() {
        let dir = tempdir().expect("temp dir");
        let db = Arc::new(Database::new_in_memory().expect("db"));
        let history = Arc::new(LaunchHistoryService::new(Arc::new(HistoryRepository::new(
            db.clone(),
        ))));
        history
            .add_with_pty_session(
                "pi-launch",
                "pi-project",
                "/workspace/pi",
                "pty-pi",
                "pi",
                "local",
                None,
                None,
                None,
                Some("/workspace/pi"),
                None,
                None,
                None,
                None,
                None,
                None,
            )
            .expect("seed Pi launch history");
        let service = SessionIndexService::new(
            Arc::new(SessionIndexRepository::new(db)),
            history.clone(),
            Arc::new(WorkspaceService::new(dir.path().join("workspaces"))),
        );
        let path = write_pi_session_file(dir.path(), "pi-unique", "/workspace/pi");
        let root = ScanRoot {
            cli_tool: "pi",
            path: dir.path().to_path_buf(),
            source: "local",
            wsl_distro: None,
            wsl_default_distro: false,
        };

        service
            .scan_file(&root, &path, &[], &mut SessionIndexScanReport::default())
            .expect("scan Pi");

        let record = history
            .find_by_pty_session_id("pty-pi")
            .expect("find history")
            .expect("record exists");
        assert_eq!(record.resume_session_id.as_deref(), Some("pi-unique"));
        assert_eq!(record.resume_source.as_deref(), Some("pi-session-file"));
    }

    #[test]
    fn pi_scan_does_not_bind_an_ambiguous_launch_record() {
        let dir = tempdir().expect("temp dir");
        let db = Arc::new(Database::new_in_memory().expect("db"));
        let history = Arc::new(LaunchHistoryService::new(Arc::new(HistoryRepository::new(
            db.clone(),
        ))));
        for (launch_id, pty_session_id) in [
            ("pi-launch-one", "pty-pi-one"),
            ("pi-launch-two", "pty-pi-two"),
        ] {
            history
                .add_with_pty_session(
                    launch_id,
                    "pi-project",
                    "/workspace/pi",
                    pty_session_id,
                    "pi",
                    "local",
                    None,
                    None,
                    None,
                    Some("/workspace/pi"),
                    None,
                    None,
                    None,
                    None,
                    None,
                    None,
                )
                .expect("seed ambiguous Pi launch history");
        }
        let service = SessionIndexService::new(
            Arc::new(SessionIndexRepository::new(db)),
            history.clone(),
            Arc::new(WorkspaceService::new(dir.path().join("workspaces"))),
        );
        let path = write_pi_session_file(dir.path(), "pi-ambiguous", "/workspace/pi");
        let root = ScanRoot {
            cli_tool: "pi",
            path: dir.path().to_path_buf(),
            source: "local",
            wsl_distro: None,
            wsl_default_distro: false,
        };

        service
            .scan_file(&root, &path, &[], &mut SessionIndexScanReport::default())
            .expect("scan Pi");

        for pty_session_id in ["pty-pi-one", "pty-pi-two"] {
            let record = history
                .find_by_pty_session_id(pty_session_id)
                .expect("find history")
                .expect("record exists");
            assert!(record.resume_session_id.is_none());
        }
    }

    /// 一条待绑定的 Pi 启动记录 + 对应的会话文件。
    fn pi_binding_fixture(
        dir: &std::path::Path,
        session_id: &str,
    ) -> (
        Arc<LaunchHistoryService>,
        SessionIndexService,
        ScanRoot,
        std::path::PathBuf,
    ) {
        let db = Arc::new(Database::new_in_memory().expect("db"));
        let history = Arc::new(LaunchHistoryService::new(Arc::new(HistoryRepository::new(
            db.clone(),
        ))));
        history
            .add_with_pty_session(
                "pi-launch",
                "pi-project",
                "/workspace/pi",
                "pty-pi",
                "pi",
                "local",
                None,
                None,
                None,
                Some("/workspace/pi"),
                None,
                None,
                None,
                None,
                None,
                None,
            )
            .expect("seed Pi launch history");
        let service = SessionIndexService::new(
            Arc::new(SessionIndexRepository::new(db)),
            history.clone(),
            Arc::new(WorkspaceService::new(dir.join("workspaces"))),
        );
        let path = write_pi_session_file(dir, session_id, "/workspace/pi");
        let root = ScanRoot {
            cli_tool: "pi",
            path: dir.to_path_buf(),
            source: "local",
            wsl_distro: None,
            wsl_default_distro: false,
        };
        (history, service, root, path)
    }

    fn pi_binding(history: &LaunchHistoryService) -> Option<String> {
        history
            .find_by_pty_session_id("pty-pi")
            .expect("find history")
            .expect("record exists")
            .resume_session_id
    }

    /// docs/123 S2b 第二轮 HIGH：扫描已放行后库变只读（gate 不再发许可）。Pi 绑定写的是
    /// 持久的启动历史，必须和索引写入一样在写之前取许可，取不到就停、一行都不写。
    #[test]
    fn pi_scan_writes_nothing_once_the_gate_stops_issuing_permits() {
        let dir = tempdir().expect("temp dir");
        let (history, service, root, path) = pi_binding_fixture(dir.path(), "pi-paused");
        service.set_background_write_gate(|| None);
        let error = service
            .scan_file(&root, &path, &[], &mut SessionIndexScanReport::default())
            .expect_err("paused");
        assert_eq!(error, crate::services::BACKGROUND_WRITES_PAUSED);
        assert_eq!(pi_binding(&history), None, "no launch-history binding");
        assert!(service
            .list_sessions(SessionIndexQuery::default())
            .expect("list")
            .is_empty());
    }

    /// 同上：只给第一个许可（Pi 绑定那一步）。索引写入必须自己再取许可，取不到就不写。
    #[test]
    fn pi_scan_index_write_takes_its_own_permit() {
        let dir = tempdir().expect("temp dir");
        let (history, service, root, path) = pi_binding_fixture(dir.path(), "pi-one-permit");
        let issued = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counter = issued.clone();
        service.set_background_write_gate(move || {
            (counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0)
                .then(crate::services::BackgroundWritePermit::unrestricted)
        });
        let error = service
            .scan_file(&root, &path, &[], &mut SessionIndexScanReport::default())
            .expect_err("paused");
        assert_eq!(error, crate::services::BACKGROUND_WRITES_PAUSED);
        assert_eq!(pi_binding(&history).as_deref(), Some("pi-one-permit"));
        assert!(service
            .list_sessions(SessionIndexQuery::default())
            .expect("list")
            .is_empty());
    }

    fn write_pi_session_file(
        root: &std::path::Path,
        session_id: &str,
        cwd: &str,
    ) -> std::path::PathBuf {
        let path = root.join(format!("{session_id}.jsonl"));
        let header = serde_json::json!({
            "type": "session",
            "version": 3,
            "id": session_id,
            "timestamp": Utc::now().to_rfc3339(),
            "cwd": cwd,
        });
        let message = serde_json::json!({
            "type": "message",
            "id": "u0000001",
            "parentId": null,
            "timestamp": Utc::now().to_rfc3339(),
            "message": { "role": "user", "content": "index this Pi session" },
        });
        fs::write(&path, format!("{header}\n{message}\n")).expect("write Pi session");
        path
    }
}

#[cfg(test)]
mod background_gate_tests {
    use super::SessionIndexService;
    use crate::repository::{Database, HistoryRepository, SessionIndexRepository};
    use crate::services::{LaunchHistoryService, WorkspaceService};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    /// docs/123 S2b（Codex S2 第二轮 #10）：门关着时后台扫描在碰库之前就返回。
    #[tokio::test]
    async fn closed_gate_skips_the_background_scan() {
        let db = Arc::new(Database::new_in_memory().expect("db"));
        let workspaces = tempfile::tempdir().expect("workspaces");
        let service = Arc::new(SessionIndexService::new(
            Arc::new(SessionIndexRepository::new(db.clone())),
            Arc::new(LaunchHistoryService::new(Arc::new(HistoryRepository::new(
                db.clone(),
            )))),
            Arc::new(WorkspaceService::new(workspaces.path().to_path_buf())),
        ));
        let asked = Arc::new(AtomicUsize::new(0));
        let counter = asked.clone();
        service.set_background_write_gate(move || {
            counter.fetch_add(1, Ordering::SeqCst);
            None
        });
        service.clone().refresh_from_cache_logged().await;
        assert_eq!(asked.load(Ordering::SeqCst), 1, "gate consulted once");
        assert_eq!(
            service.last_scan_report(),
            Default::default(),
            "no scan ran while the gate was closed"
        );
    }
}
