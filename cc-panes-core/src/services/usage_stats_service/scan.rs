//! 扫描会话文件，把用量写进统计表。

use super::file_meta::{file_len, modified_mtime_ms};
use super::scan_roots::{collect_scan_roots, ScanRoot, Twin};
use super::UsageStatsService;
use crate::models::{SessionUsageScan, UsageModelDelta, UsageSessionRecord, UsageStatsDelta};
use crate::services::cli_sessions::{RootContext, UsageScanner};
use crate::services::usage_activity;
use anyhow::{anyhow, Context, Result};
use std::fs;
use std::path::{Path, PathBuf};
use tracing::{debug, info, warn};

/// 统计算法版本。变更（如 Claude message.id 去重）时 +1：
/// 启动检测到版本不一致会清空 scan_state 强制全量重扫，历史聚合行被 REPLACE 重算。
/// v5：新增用户提问数 / 按模型 token / 会话跨度，需要全量回填。
const USAGE_SCAN_ALGO_VERSION: u64 = 5;
/// 版本号伪装成一条 scan_state 记录存储（jsonl_path 用 sentinel，不会与真实路径冲突）
const USAGE_SCAN_ALGO_VERSION_KEY: &str = "_algo_version";

/// 按天、按模型的聚合与会话记录。
type AggregatedUsage = (
    Vec<UsageStatsDelta>,
    Vec<UsageModelDelta>,
    Option<UsageSessionRecord>,
);

impl UsageStatsService {
    /// 统计算法版本门：版本变更时清空 scan_state，强制全量重扫重算历史聚合。
    /// 需要重置却拿不到写库许可时返回 `false`，调用方必须停止本轮扫描。
    pub(super) fn ensure_scan_algo_version(&self) -> bool {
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

    pub(super) fn scan_all_usage_files(&self) -> Result<()> {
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

    pub(super) fn scan_roots(&self, roots: Vec<ScanRoot>) {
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

    pub(super) fn list_root_files(&self, root: &ScanRoot) -> Vec<PathBuf> {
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

    /// 记下单个文件的失败（不影响其他文件）；写库被暂停时返回 `false`。
    pub(super) fn may_continue(&self, root: &ScanRoot, path: &Path, result: Result<()>) -> bool {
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

    /// 上次扫描时的（大小，修改时间）。
    pub(super) fn scan_state(&self, key: &str) -> Result<Option<(u64, i64)>> {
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

    pub(super) fn scan_file(&self, scanner: &dyn UsageScanner, path: &Path) -> Result<()> {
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
    pub(super) fn aggregate(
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
    pub(super) fn store_usage(
        &self,
        recorded_as: &str,
        aggregated: Option<AggregatedUsage>,
    ) -> Result<()> {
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
}
