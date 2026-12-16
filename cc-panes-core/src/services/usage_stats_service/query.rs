//! 用量查询：按天、按 CLI 汇总与首页活跃度。

use super::UsageStatsService;
use crate::models::{UsageActivityResult, UsageDayPoint, UsageQueryResult, UsageTotals};
use crate::services::usage_activity;
use crate::utils::{error::AppError, AppResult};
use chrono::{Duration as ChronoDuration, Local};
use std::collections::{BTreeMap, HashMap};

impl UsageStatsService {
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
