//! 当前会话按公开 API 价估算的累计费用。

use super::context::{now_millis, ContextRequest};
use super::session_files::find_context_session_file;
use super::UsageStatsService;
use crate::models::{ContextUsageStatus, SessionCostSnapshot};
use crate::services::cli_sessions::{store, CostReader};
use crate::services::session_cost::{CostLedger, PRICING_AS_OF};
use std::path::PathBuf;
use tracing::warn;

const MAX_SESSION_COST_LEDGERS: usize = 64;

#[derive(Debug)]
pub(super) struct SessionCostEntry {
    pub(super) path: PathBuf,
    pub(super) resume_id: String,
    pub(super) ledger: CostLedger,
}

impl UsageStatsService {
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
        let mut result = self.session_cost_for_pty_uncached(pty_session_id);
        if let Ok(mut reads) = self.session_cost_reads.lock() {
            reads.remove(pty_session_id);
        }
        if result.rate_limits.is_none() {
            // Claude 的 transcript 不记额度，改读 statusLine 交接文件（issue #62）。
            result.rate_limits = self.data_dir.get().and_then(|dir| {
                crate::services::claude_rate_limits::latest_for_session(dir, pty_session_id)
            });
        }
        result
    }

    /// 设置应用数据目录，只认第一次。
    pub fn set_data_dir(&self, data_dir: PathBuf) {
        let _ = self.data_dir.set(data_dir);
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
        let Some(mut entry) = self.take_cost_entry(pty_session_id, &request) else {
            // transcript 尚未落盘 = 新会话还没开始。
            return empty_session_cost(
                ContextUsageStatus::Waiting,
                "WAITING_FIRST_RESPONSE",
                observed_at,
            );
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
        self.store_cost_entry(pty_session_id, entry);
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

    /// 取出这个会话的账本；身份变了或文件没了就重新找会话文件，找不到返回 `None`。
    fn take_cost_entry(
        &self,
        pty_session_id: &str,
        request: &ContextRequest,
    ) -> Option<SessionCostEntry> {
        // 账本取出来处理：读大文件时不持锁，别的会话的轮询不用排队。
        let cached = self
            .session_costs
            .lock()
            .ok()
            .and_then(|mut costs| costs.remove(pty_session_id))
            .filter(|entry| entry.resume_id == request.resume_id && entry.path.is_file());
        match cached {
            Some(entry) => Some(entry),
            None => {
                let path = find_context_session_file(self, request)?;
                Some(SessionCostEntry {
                    path,
                    resume_id: request.resume_id.clone(),
                    ledger: CostLedger::default(),
                })
            }
        }
    }

    fn store_cost_entry(&self, pty_session_id: &str, entry: SessionCostEntry) {
        if let Ok(mut costs) = self.session_costs.lock() {
            if costs.len() >= MAX_SESSION_COST_LEDGERS {
                // 淘汰只是下次轮询重读一遍，不会算错。
                costs.clear();
            }
            costs.insert(pty_session_id.to_string(), entry);
        }
    }
}

pub(super) fn cost_reader(cli: &str) -> Option<&'static dyn CostReader> {
    store(cli)?.cost_reader()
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
