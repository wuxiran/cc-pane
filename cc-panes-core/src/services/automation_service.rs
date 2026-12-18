//! Automations：定时把 prompt 派给 ACP agent（docs/55 H1 最小版落地）。
//!
//! 形态对齐 Orca Automations 的核心（cron 日程 + 错过宽限 + 运行历史），
//! 但派发目标是 **ACP headless 会话**——不开标签、不占 PTY，到点起一个
//! 无人值守 chat 会话灌 prompt，回合结束记录 stopReason 后回收。agent 经
//! 注入的 ccpanes MCP 想开终端/派工都能自己来，因此不需要 Orca 那种
//! 「无窗口则 skip」的限制。明确不做（判定沿用 docs/55 H1）：外部 cron
//! 管理器聚合、事件规则引擎、自动重试链。
//!
//! 存储走文件（与 launch profiles / agent-chats meta 同一先例，避免 DB
//! migration）：`<data>/automations/defs/<id>.json` + `runs/<id>.jsonl`。

use std::fs::File;
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, Local, Utc};
use futures_util::future::BoxFuture;
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::runtime::Handle;
use tokio::sync::watch;
use tracing::{info, warn};
use uuid::Uuid;

use super::acp_engine::desktop_required;
use crate::events::EventEmitter;
use crate::utils::{atomic_file, file_lock::FileLock, orchestrator_manifest, AppError, AppResult};

pub const AUTOMATIONS_CHANGED_EVENT: &str = "automations-changed";
pub const AUTOMATION_CHAT_PREFIX: &str = "auto-";
pub const AUTOMATION_HOST_FIELD: &str = "automationHost";
pub const DAEMON_AUTOMATIONS_ENV: &str = "CC_PANES_DAEMON_AUTOMATIONS";
/// 调度 tick 周期。cron 的最小粒度是分钟，30s 足够且撞不上边界抖动。
const TICK_INTERVAL: Duration = Duration::from_secs(30);
const RUNS_KEEP: usize = 50;
const DEFAULT_GRACE_MINUTES: u32 = 10;
const DEFAULT_TIMEOUT_MINUTES: u32 = 30;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AutomationDef {
    #[serde(default)]
    pub id: String,
    pub name: String,
    pub prompt: String,
    /// agent 的工作目录（必须存在，spawn 前校验——portable-pty HOME 回退
    /// 同族坑）。
    pub cwd: String,
    /// 所属工作空间（docs/98 workspace-first）：UI 按它分组、在其项目里选 cwd。
    /// 旧定义缺省为 None；物理存储仍是单一目录，调度器只需一处扫。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_name: Option<String>,
    /// ACP 引擎 id（内置或 engines.json 自定义）。
    pub engine_id: String,
    /// 5 字段 cron（分 时 日 月 周）。
    pub schedule: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_grace")]
    pub grace_minutes: u32,
    #[serde(default = "default_timeout")]
    pub timeout_minutes: u32,
    #[serde(default = "default_true")]
    pub auto_approve: bool,
    #[serde(default)]
    pub created_at: i64,
    #[serde(default)]
    pub updated_at: i64,
    /// 下一次到期时间（unix millis）。保存/错过/派发后前移。
    #[serde(default)]
    pub next_run_at: Option<i64>,
}

fn default_true() -> bool {
    true
}
fn default_grace() -> u32 {
    DEFAULT_GRACE_MINUTES
}
fn default_timeout() -> u32 {
    DEFAULT_TIMEOUT_MINUTES
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AutomationRun {
    pub id: String,
    pub automation_id: String,
    pub scheduled_for: i64,
    pub started_at: i64,
    #[serde(default)]
    pub finished_at: Option<i64>,
    /// completed | failed | skipped_missed | skipped_overlap
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// 解析 5 字段 cron（分 时 日 月 周）。`cron` crate 是 6/7 字段（带秒），统一前置 "0 "。
/// 工作台定时也走这里，不另写解析器。
pub fn parse_cron(schedule: &str) -> AppResult<cron::Schedule> {
    let normalized = format!("0 {}", schedule.trim());
    cron::Schedule::from_str(&normalized).map_err(|error| {
        AppError::coded(
            "AUTOMATION_BAD_SCHEDULE",
            format!("Invalid cron schedule '{schedule}': {error}"),
        )
    })
}

/// 5 字段 cron → 下一次到期（unix millis）。`cron` crate 是 6/7 字段
/// （带秒），统一前置 "0 "。
pub fn next_occurrence_millis(schedule: &str, after: DateTime<Local>) -> AppResult<i64> {
    parse_cron(schedule)?
        .after(&after)
        .next()
        .map(|next| next.timestamp_millis())
        .ok_or_else(|| {
            AppError::coded(
                "AUTOMATION_BAD_SCHEDULE",
                format!("Cron schedule '{schedule}' has no future occurrence"),
            )
        })
}

/// 一次 tick 对单个定义的裁决（纯函数，可测）。
#[derive(Debug, PartialEq, Eq)]
pub enum TickAction {
    /// 未到期或未启用。
    Wait,
    /// 到期且在宽限内：派发。
    Dispatch { scheduled_for: i64 },
    /// 超宽限：记 skipped_missed 并前移。
    SkipMissed { scheduled_for: i64 },
}

pub fn plan_tick(def: &AutomationDef, now_millis: i64) -> TickAction {
    if !def.enabled {
        return TickAction::Wait;
    }
    let Some(next_run_at) = def.next_run_at else {
        return TickAction::Wait;
    };
    if now_millis < next_run_at {
        return TickAction::Wait;
    }
    let grace_millis = i64::from(def.grace_minutes) * 60_000;
    if now_millis.saturating_sub(next_run_at) <= grace_millis {
        TickAction::Dispatch {
            scheduled_for: next_run_at,
        }
    } else {
        TickAction::SkipMissed {
            scheduled_for: next_run_at,
        }
    }
}

/// The adapter chooses the engine and any desktop-only preparation. A run is
/// always stopped by the scheduler on completion, timeout or term cancellation.
pub trait AutomationEngine: Send + Sync {
    fn validate(&self, engine: &str) -> AppResult<()>;
    fn supports(&self, _engine: &str) -> bool {
        true
    }
    fn execute<'a>(
        &'a self,
        chat: &'a str,
        def: &'a AutomationDef,
    ) -> BoxFuture<'a, AppResult<String>>;
    fn stop<'a>(&'a self, chat: &'a str) -> BoxFuture<'a, AppResult<()>>;
}

pub type Permit = Box<dyn Send + 'static>;
type Accepted = tokio::sync::oneshot::Sender<AppResult<()>>;
type Admit = dyn Fn() -> AppResult<Permit> + Send + Sync;

pub struct AutomationService {
    dir: PathBuf,
    runtime: Handle,
    engine: Arc<dyn AutomationEngine>,
    events: Arc<dyn EventEmitter>,
    admit: Arc<Admit>,
    desktop: Option<PathBuf>,
    shutdown: watch::Sender<bool>,
}

impl AutomationService {
    pub fn new(
        dir: PathBuf,
        runtime: Handle,
        engine: Arc<dyn AutomationEngine>,
        events: Arc<dyn EventEmitter>,
        admit: impl Fn() -> AppResult<Permit> + Send + Sync + 'static,
    ) -> Self {
        Self {
            dir,
            runtime,
            engine,
            events,
            admit: Arc::new(admit),
            desktop: None,
            shutdown: watch::channel(false).0,
        }
    }

    /// In auto mode, defer to a live host that explicitly advertises this
    /// feature. An older daemon has no marker and leaves the desktop in charge.
    pub fn follow_host(mut self, data_dir: PathBuf) -> Self {
        self.desktop = Some(data_dir);
        self
    }

    fn daemon_endpoint(&self) -> Option<(u16, String)> {
        let path = self
            .desktop
            .as_ref()?
            .join(orchestrator_manifest::ORCHESTRATOR_MANIFEST_FILE);
        let raw = std::fs::read_to_string(path).ok()?;
        let manifest: serde_json::Value = serde_json::from_str(&raw).ok()?;
        let pid = u32::try_from(manifest["pid"].as_u64()?).ok()?;
        if manifest[AUTOMATION_HOST_FIELD] != "daemon"
            || manifest["lifecycle"] != "ready"
            || !crate::utils::process_alive::process_alive(pid)
        {
            return None;
        }
        let endpoint = orchestrator_manifest::parse_bridge_endpoint(&raw)?;
        (manifest["bridge"]["token"].as_str()? == endpoint.1).then_some(endpoint)
    }

    fn mutation_lock(&self) -> AppResult<FileLock> {
        let path = self.dir.join("locks").join("definitions.lock");
        for _ in 0..50 {
            if let Some(lock) = try_lock(&path)? {
                return Ok(lock);
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        Err(AppError::coded(
            "AUTOMATION_BUSY",
            "Another automation update is running",
        ))
    }

    fn defs_dir(&self) -> PathBuf {
        self.dir.join("defs")
    }

    fn runs_path(&self, automation_id: &str) -> PathBuf {
        self.dir.join("runs").join(format!("{automation_id}.jsonl"))
    }

    pub fn list(&self) -> Vec<AutomationDef> {
        let Ok(entries) = std::fs::read_dir(self.defs_dir()) else {
            return Vec::new();
        };
        let mut defs: Vec<AutomationDef> = entries
            .flatten()
            .filter(|entry| {
                entry
                    .path()
                    .extension()
                    .is_some_and(|extension| extension == "json")
            })
            .filter_map(|entry| std::fs::read_to_string(entry.path()).ok())
            .filter_map(|raw| serde_json::from_str::<AutomationDef>(&raw).ok())
            .filter(|def| self.def_path(&def.id).is_ok())
            .collect();
        defs.sort_by_key(|def| std::cmp::Reverse(def.updated_at));
        defs
    }

    pub fn save(&self, def: AutomationDef) -> AppResult<AutomationDef> {
        let _lock = self.mutation_lock()?;
        self.save_locked(def)
    }

    fn save_locked(&self, mut def: AutomationDef) -> AppResult<AutomationDef> {
        if def.name.trim().is_empty() {
            return Err(AppError::coded(
                "AUTOMATION_NAME_REQUIRED",
                "Automation name cannot be empty",
            ));
        }
        if def.prompt.trim().is_empty() {
            return Err(AppError::coded(
                "AUTOMATION_PROMPT_REQUIRED",
                "Automation prompt cannot be empty",
            ));
        }
        if !std::path::Path::new(&def.cwd).is_dir() {
            return Err(AppError::coded(
                "AUTOMATION_CWD_INVALID",
                format!("Automation cwd does not exist: {}", def.cwd),
            ));
        }
        // 引擎必须能解析（提前失败，不等到点才发现没装）。
        self.engine.validate(&def.engine_id)?;
        let now = unix_millis();
        if def.id.trim().is_empty() {
            def.id = Uuid::new_v4().to_string();
            def.created_at = now;
        }
        def.updated_at = now;
        // 校验 cron 并计算下一次到期。
        def.next_run_at = Some(next_occurrence_millis(&def.schedule, Local::now())?);
        self.write_def(&def)?;
        Ok(def)
    }

    /// 按 id 取单个定义（远程桥的详情 / 启停 / 更新用）。
    pub fn get(&self, automation_id: &str) -> AppResult<AutomationDef> {
        let path = self.def_path(automation_id)?;
        std::fs::read_to_string(&path)
            .ok()
            .and_then(|raw| serde_json::from_str::<AutomationDef>(&raw).ok())
            .ok_or_else(|| AppError::coded("AUTOMATION_NOT_FOUND", "Automation was not found"))
    }

    /// 更新已有定义：id 以参数为准，`created_at` 沿用旧值（客户端不必回传）。
    pub fn update(&self, automation_id: &str, mut def: AutomationDef) -> AppResult<AutomationDef> {
        let _lock = self.mutation_lock()?;
        let existing = self.get(automation_id)?;
        def.id = existing.id;
        def.created_at = existing.created_at;
        self.save_locked(def)
    }

    /// 启用 / 停用（可逆；远程桥只开放这一种「下线」方式，不开放硬删除）。
    pub fn set_enabled(&self, automation_id: &str, enabled: bool) -> AppResult<AutomationDef> {
        let _lock = self.mutation_lock()?;
        let def = self.get(automation_id)?;
        self.save_locked(AutomationDef { enabled, ..def })
    }

    pub fn delete(&self, automation_id: &str) -> AppResult<()> {
        let _lock = self.mutation_lock()?;
        let path = self.def_path(automation_id)?;
        if path.exists() {
            std::fs::remove_file(&path)
                .map_err(|error| AppError::from(format!("Unable to delete automation: {error}")))?;
        }
        let _ = std::fs::remove_file(self.runs_path(automation_id));
        Ok(())
    }

    pub fn runs(&self, automation_id: &str) -> Vec<AutomationRun> {
        if self.def_path(automation_id).is_err() {
            return Vec::new();
        }
        let Ok(raw) = std::fs::read_to_string(self.runs_path(automation_id)) else {
            return Vec::new();
        };
        let mut runs: Vec<AutomationRun> = raw
            .lines()
            .filter_map(|line| serde_json::from_str(line).ok())
            .collect();
        runs.reverse();
        runs.truncate(RUNS_KEEP);
        runs
    }

    fn def_path(&self, automation_id: &str) -> AppResult<PathBuf> {
        let id = automation_id.trim();
        let safe = !id.is_empty()
            && id.len() <= 64
            && id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
        if !safe {
            return Err(AppError::coded(
                "AUTOMATION_BAD_ID",
                "Automation id is invalid",
            ));
        }
        Ok(self.defs_dir().join(format!("{id}.json")))
    }

    fn write_def(&self, def: &AutomationDef) -> AppResult<()> {
        let path = self.def_path(&def.id)?;
        std::fs::create_dir_all(self.defs_dir()).map_err(|error| {
            AppError::from(format!("Unable to create automations dir: {error}"))
        })?;
        let raw =
            serde_json::to_string_pretty(def).map_err(|error| AppError::from(error.to_string()))?;
        atomic_file::write_atomic(&path, raw)
            .map_err(|error| AppError::from(format!("Unable to write automation: {error}")))
    }

    fn append_run(&self, run: &AutomationRun) -> AppResult<()> {
        use std::io::Write;
        let _lock = self.mutation_lock()?;
        if !self.def_path(&run.automation_id)?.is_file() {
            // Deleting an automation also deletes its history.
            return Ok(());
        }
        std::fs::create_dir_all(self.dir.join("runs"))?;
        let mut options = std::fs::OpenOptions::new();
        options.append(true).create(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(self.runs_path(&run.automation_id))?;
        let mut line = serde_json::to_vec(run).map_err(|e| AppError::from(e.to_string()))?;
        line.push(b'\n');
        file.write_all(&line)?;
        Ok(())
    }

    pub fn emit_changed(&self) {
        if let Err(error) = self.events.emit(AUTOMATIONS_CHANGED_EVENT, json!({})) {
            warn!(%error, "could not announce an automation change");
        }
    }

    pub fn start_scheduler(self: &Arc<Self>) {
        let mut stopped = self.shutdown.subscribe();
        let service = Arc::downgrade(self);
        self.runtime.spawn(async move {
            let mut timer = tokio::time::interval(TICK_INTERVAL);
            timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tokio::select! {
                    biased;
                    _ = stopped.changed() => return,
                    _ = timer.tick() => {
                        let Some(service) = service.upgrade() else { return };
                        if let Err(error) = tokio::task::spawn_blocking(move || service.tick()).await {
                            warn!(%error, "automation scheduler failed");
                        }
                    }
                }
            }
        });
    }

    pub fn shutdown(&self) {
        self.shutdown.send_replace(true);
    }

    fn tick(self: &Arc<Self>) {
        if *self.shutdown.borrow() {
            return;
        }
        let delegated = self.daemon_endpoint().is_some();
        for def in self.list() {
            if (delegated && !desktop_required(&def.engine_id))
                || !self.engine.supports(&def.engine_id)
                || plan_tick(&def, unix_millis()) == TickAction::Wait
            {
                continue;
            }
            if let Err(error) = self.dispatch(&def.id, None) {
                warn!(automation = %def.id, %error, "could not claim automation");
            }
        }
    }

    /// Only a desktop UI command follows the advertised endpoint. A REST
    /// handler must never proxy back into itself.
    pub async fn run_from_desktop(self: &Arc<Self>, id: &str) -> AppResult<()> {
        if desktop_required(&self.get(id)?.engine_id) {
            return self.run_now(id).await;
        }
        if let Some((port, token)) = self.daemon_endpoint() {
            let client = reqwest::Client::builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .retry(reqwest::retry::never())
                .timeout(Duration::from_secs(10))
                .build()
                .map_err(|e| AppError::from(e.to_string()))?;
            let reply = client
                .post(format!(
                    "http://127.0.0.1:{port}/automations/{}/run",
                    id.trim()
                ))
                .bearer_auth(token)
                .send()
                .await
                .map_err(|e| AppError::from(e.to_string()))?;
            if reply.status() == reqwest::StatusCode::ACCEPTED {
                return Ok(());
            }
            let body = reply.json::<serde_json::Value>().await.unwrap_or_default();
            return Err(AppError::coded(
                body["code"]
                    .as_str()
                    .unwrap_or("AUTOMATION_HOST_UNAVAILABLE"),
                body["message"]
                    .as_str()
                    .unwrap_or("The automation host rejected this run"),
            ));
        }
        self.run_now(id).await
    }

    pub async fn run_now(self: &Arc<Self>, id: &str) -> AppResult<()> {
        let service = self.clone();
        let id = id.to_owned();
        let (ready, accepted) = tokio::sync::oneshot::channel();
        tokio::task::spawn_blocking(move || service.dispatch(&id, Some(ready)))
            .await
            .map_err(|e| AppError::from(e.to_string()))??;
        accepted
            .await
            .map_err(|_| AppError::from("Automation host stopped before admission"))?
    }

    fn admit(&self, engine: &str) -> AppResult<Permit> {
        if !self.engine.supports(engine) {
            return Err(AppError::coded(
                "AUTOMATION_DESKTOP_REQUIRED",
                "This engine requires the desktop",
            ));
        }
        if *self.shutdown.borrow()
            || (!desktop_required(engine) && self.daemon_endpoint().is_some())
        {
            return Err(AppError::coded(
                "AUTOMATION_HOST_UNAVAILABLE",
                "This host is not accepting automation runs",
            ));
        }
        (self.admit)()
    }

    /// Re-read under the cross-process lock. The old and new host may both
    /// observe a due entry but only one can advance that occurrence. If the
    /// atomic write fails, no headless session is started.
    fn dispatch(self: &Arc<Self>, id: &str, mut ready: Option<Accepted>) -> AppResult<()> {
        let manual = ready.is_some();
        let lock = self.mutation_lock()?;
        let mut def = self.get(id)?;
        if def.id != id || id != id.trim() {
            return Err(AppError::coded(
                "AUTOMATION_BAD_ID",
                "Mismatched automation id",
            ));
        }
        let now = unix_millis();
        let action = if manual {
            TickAction::Dispatch { scheduled_for: now }
        } else {
            plan_tick(&def, now)
        };
        let scheduled_for = match action {
            TickAction::Wait => return Ok(()),
            TickAction::Dispatch { scheduled_for } | TickAction::SkipMissed { scheduled_for } => {
                scheduled_for
            }
        };
        let permit = self.admit(&def.engine_id)?;
        let run_lock = try_lock(&self.dir.join("locks").join(format!("run-{id}.lock")))?;
        if !manual {
            match next_occurrence_millis(&def.schedule, Local::now()) {
                Ok(next) => def.next_run_at = Some(next),
                Err(_) => {
                    def.enabled = false;
                    def.next_run_at = None;
                }
            }
            self.write_def(&def)?;
        }
        drop(lock);
        let mut run = AutomationRun {
            id: Uuid::new_v4().to_string(),
            automation_id: def.id.clone(),
            scheduled_for,
            started_at: now,
            finished_at: Some(now),
            status: String::new(),
            stop_reason: None,
            detail: None,
        };
        if matches!(action, TickAction::SkipMissed { .. }) || run_lock.is_none() {
            let (status, reason) = if matches!(action, TickAction::SkipMissed { .. }) {
                (
                    "skipped_missed",
                    format!("missed by more than {} minutes", def.grace_minutes),
                )
            } else {
                (
                    "skipped_overlap",
                    "previous run is still in flight".to_string(),
                )
            };
            run.status = status.into();
            run.detail = Some(reason);
            self.append_run(&run)?;
            if let Some(tx) = ready {
                let _ = tx.send(Ok(()));
            }
            self.emit_changed();
            return Ok(());
        }
        if !manual {
            self.emit_changed();
        }
        let service = self.clone();
        self.runtime.spawn(async move {
            let _guard = (permit, run_lock);
            info!(automation = %def.id, manual, "automation dispatch begin");
            let mut started = false;
            let result = service.execute(&def, &mut ready, &mut started).await;
            if !started {
                if let Some(tx) = ready {
                    let _ = tx.send(result.map(|_| ()));
                } else if let Err(error) = service.restore_unstarted(&def, scheduled_for) {
                    warn!(%error, automation = %def.id, "failed to restore unstarted automation");
                }
                return;
            }
            match result {
                Ok(reason) => {
                    run.status = "completed".into();
                    run.stop_reason = Some(reason);
                }
                Err(error) => {
                    run.status = "failed".into();
                    run.detail = Some(error.to_string());
                }
            }
            run.finished_at = Some(unix_millis());
            if let Err(error) = service.append_run(&run) {
                warn!(automation = %def.id, %error, "failed to record automation result");
            }
            drop(_guard);
            service.emit_changed();
        });
        Ok(())
    }

    /// Only a run whose engine future was never polled is eligible. Never
    /// overwrite an intervening edit, deletion, or a later occurrence.
    fn restore_unstarted(&self, claimed: &AutomationDef, due: i64) -> AppResult<()> {
        let lock = self.mutation_lock()?;
        let mut latest = self.get(&claimed.id)?;
        if &latest == claimed {
            latest.enabled = true;
            latest.next_run_at = Some(due);
            self.write_def(&latest)?;
            drop(lock);
            self.emit_changed();
        }
        Ok(())
    }

    async fn execute(
        &self,
        def: &AutomationDef,
        ready: &mut Option<Accepted>,
        started: &mut bool,
    ) -> AppResult<String> {
        let mut cancelled = self.shutdown.subscribe();
        self.admit(&def.engine_id)?;
        let chat = format!("{AUTOMATION_CHAT_PREFIX}{}-{}", def.id, unix_millis());
        let timeout = Duration::from_secs(u64::from(def.timeout_minutes.max(1)) * 60);
        let outcome = tokio::select! {
            biased;
            _ = cancelled.changed() => Err(AppError::coded("AUTOMATION_HANDOVER", "Automation host changed")),
            result = async {
                *started = true;
                if let Some(tx) = ready.take() { let _ = tx.send(Ok(())); }
                tokio::time::timeout(timeout, self.engine.execute(&chat, def)).await
            } => result.unwrap_or_else(|_| Err(AppError::coded(
                    "AUTOMATION_TIMEOUT", format!("Run exceeded {} minutes", def.timeout_minutes)
                ))),
        };
        if !*started {
            return outcome;
        }
        if let Err(error) = self.engine.stop(&chat).await {
            warn!(automation = %def.id, %error, "failed to stop automation chat session");
        }
        outcome
    }
}

fn unix_millis() -> i64 {
    Utc::now().timestamp_millis()
}

/// Released when the guard drops; a crash releases it when the OS closes the handle.
/// Never remove a lock file while a competing process may still have it open.
fn try_lock(path: &Path) -> AppResult<Option<FileLock>> {
    std::fs::create_dir_all(path.parent().expect("managed lock directory"))?;
    let mut options = File::options();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let file = options.open(path)?;
    match FileLock::try_acquire(file) {
        Ok(lock) => Ok(Some(lock)),
        Err(std::fs::TryLockError::WouldBlock) => Ok(None),
        Err(std::fs::TryLockError::Error(error)) => Err(error.into()),
    }
}

#[cfg(test)]
#[path = "automation_tests.rs"]
mod tests;
