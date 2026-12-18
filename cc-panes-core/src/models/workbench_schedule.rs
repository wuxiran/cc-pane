//! 工作台卡片的定时规则（`TaskThread.schedules[]`）。
//!
//! 一张卡可以挂多条定时：到点把 prompt 发进卡上空闲的会话，或在卡的工作空间里用卡的 CLI
//! 开一个新会话。规则在本地时区解释；cron 解析与下一次到期计算复用 Automations 的实现。
use serde::{Deserialize, Serialize};

/// 定时触发后发给前端执行的事件（payload: [`ScheduleFire`]）。
pub const WORKBENCH_SCHEDULE_FIRE_EVENT: &str = "workbench-schedule-fire";

/// 「每隔」的单位。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum IntervalUnit {
    Minutes,
    Hours,
}

/// 规则本体。星期一律 0 = 周日 … 6 = 周六；时间 `HH:MM`（本地时间）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ScheduleRule {
    /// 每隔 N 分钟 / N 小时；`days` 非空时只在这几天
    #[serde(rename_all = "camelCase")]
    Interval {
        every: u32,
        unit: IntervalUnit,
        #[serde(default)]
        days: Vec<u8>,
    },
    /// 每天这几个时间
    #[serde(rename_all = "camelCase")]
    Daily { times: Vec<String> },
    /// 每周这几天的这几个时间（工作日 = 1..=5）
    #[serde(rename_all = "camelCase")]
    Weekly { days: Vec<u8>, times: Vec<String> },
    /// 每月第 N 天（1-31；没有这一天的月份跳过）
    #[serde(rename_all = "camelCase")]
    Monthly { day: u8, times: Vec<String> },
    /// 只执行一次：RFC 3339，或不带时区的本地时间 `YYYY-MM-DDTHH:MM`
    #[serde(rename_all = "camelCase")]
    Once { at: String },
    /// 自定义 5 字段 cron（分 时 日 月 周，周 0/7 = 周日）
    #[serde(rename_all = "camelCase")]
    Cron { expr: String },
}

/// 生效时间段（含两端）。`start > end` 表示跨午夜（如 22:00–06:00）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScheduleWindow {
    pub start: String,
    pub end: String,
}

/// 到点时已经过了宽限期（电脑睡着 / 应用没开）怎么办。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MissedPolicy {
    /// 补跑一次（多次错过只补一次）
    #[default]
    CatchUp,
    Skip,
}

/// 到点时上一次还没跑完（卡上的会话在忙）怎么办。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OverlapPolicy {
    #[default]
    Skip,
    /// 等会话闲下来再发（只排一次）
    Queue,
    /// 另开一个新会话
    NewSession,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScheduleOptions {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<ScheduleWindow>,
    /// `YYYY-MM-DD`（本地日期，含）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_date: Option<String>,
    /// `YYYY-MM-DD`（本地日期，含）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_date: Option<String>,
    /// 最多执行 N 次（只数真正发出去的，跳过 / 错过不算）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_runs: Option<u32>,
    #[serde(default)]
    pub missed: MissedPolicy,
    #[serde(default)]
    pub overlap: OverlapPolicy,
}

/// 一条定时（存储形态，也是契约里 `schedules[]` 的主体）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkbenchSchedule {
    pub id: String,
    pub task_id: String,
    pub rule: ScheduleRule,
    pub options: ScheduleOptions,
    /// 每次发的话；`None` = 用卡的目标 / 第一句话
    pub prompt: Option<String>,
    /// `false` = 已暂停
    pub enabled: bool,
    /// 下一次到期（RFC 3339 UTC）；`None` = 不会再触发（暂停 / 已到期 / 次数用完）
    pub next_run_at: Option<String>,
    /// 已发出去的次数
    pub run_count: u32,
    /// 因会话在忙排着队的那一次（原定时间）
    pub queued_for: Option<String>,
    /// 「每隔」不整除一天时的起算点
    pub anchor_at: String,
    pub last_run_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// 一次触发的记录（运行历史）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkbenchScheduleRun {
    pub id: String,
    pub schedule_id: String,
    pub task_id: String,
    /// 原定时间
    pub scheduled_for: String,
    pub fired_at: String,
    /// pending（等前端执行）| sent | launched | queued | skipped_busy | missed | failed
    pub status: String,
    /// send（发进已有会话）| launch（开新会话）
    pub action: Option<String>,
    pub session_id: Option<String>,
    pub detail: Option<String>,
    /// manual（立即运行）| schedule | catch_up
    pub trigger: String,
}

/// 契约里的一条定时：存储字段 + 人话摘要 + 最近几次运行。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadSchedule {
    #[serde(flatten)]
    pub schedule: WorkbenchSchedule,
    /// 人话摘要，如「工作日 每 30 分钟 · 09:00–18:00」
    pub summary: String,
    /// 最近的运行（新的在前）
    pub recent_runs: Vec<WorkbenchScheduleRun>,
}

/// 新建 / 改一条定时。`id` 为空 = 新建。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetWorkbenchScheduleRequest {
    #[serde(default)]
    pub id: Option<String>,
    pub rule: ScheduleRule,
    #[serde(default)]
    pub options: ScheduleOptions,
    #[serde(default)]
    pub prompt: Option<String>,
    #[serde(default)]
    pub enabled: Option<bool>,
}

/// 到点了：交给前端执行（发进会话 / 开新会话），执行完用 `workbench_report_schedule_run` 回报。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScheduleFire {
    pub run_id: String,
    pub schedule_id: String,
    pub task_id: String,
    /// send | launch
    pub action: String,
    /// action = send 时要发进的会话
    pub session_id: Option<String>,
    pub prompt: String,
    /// 开新会话用的 CLI（卡上最近会话的 CLI / 建卡时选的 CLI）
    pub cli: Option<String>,
    pub project_path: String,
    pub workspace_name: Option<String>,
}
