//! 标签定时任务（docs/127）：到点把一句话发进某个终端 / 对话标签。
//! 规则与选项复用工作台定时的类型（[`super::workbench_schedule`]）。
use super::workbench_schedule::{ScheduleOptions, ScheduleRule, WorkbenchSchedule};
use serde::{Deserialize, Serialize};

/// 到点了，请前端投递（payload: [`TabScheduleFire`]）。
pub const TAB_SCHEDULE_FIRE_EVENT: &str = "tab-schedule-fire";
/// 定时有改动（无负载），前端重新拉列表。
pub const TAB_SCHEDULES_CHANGED_EVENT: &str = "tab-schedules-changed";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TabKind {
    #[default]
    Terminal,
    AgentChat,
}

impl TabKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Terminal => "terminal",
            Self::AgentChat => "agentChat",
        }
    }

    pub fn parse(value: &str) -> Self {
        match value {
            "agentChat" => Self::AgentChat,
            _ => Self::Terminal,
        }
    }
}

/// 一条定时（存储形态）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TabSchedule {
    pub id: String,
    pub tab_id: String,
    pub tab_title: Option<String>,
    pub tab_kind: TabKind,
    pub pane_id: Option<String>,
    pub session_id: Option<String>,
    pub project_path: Option<String>,
    pub cli_tool: Option<String>,
    pub name: Option<String>,
    pub prompt: String,
    pub rule: ScheduleRule,
    pub options: ScheduleOptions,
    pub enabled: bool,
    pub next_run_at: Option<String>,
    pub queued_for: Option<String>,
    pub run_requested_at: Option<String>,
    pub last_run_at: Option<String>,
    /// 真正发出去的次数
    pub run_count: u32,
    /// 非空 = 标签已关闭，定时停着
    pub closed_at: Option<String>,
    /// user | agent | phone
    pub created_by: String,
    pub created_at: String,
    pub updated_at: String,
    #[serde(skip)]
    pub anchor_at: String,
    /// 软删除时间；不出现在契约里
    #[serde(skip)]
    pub deleted_at: Option<String>,
}

impl TabSchedule {
    /// 还会不会触发（关标签时要提醒的就是这些）。
    pub fn is_active(&self) -> bool {
        self.enabled
            && self.closed_at.is_none()
            && self.deleted_at.is_none()
            && (self.next_run_at.is_some()
                || self.queued_for.is_some()
                || self.run_requested_at.is_some())
    }

    /// 规则引擎吃的形态。
    pub fn rule_view(&self) -> WorkbenchSchedule {
        WorkbenchSchedule {
            id: self.id.clone(),
            task_id: self.tab_id.clone(),
            rule: self.rule.clone(),
            options: self.options.clone(),
            prompt: None,
            enabled: self.enabled,
            next_run_at: self.next_run_at.clone(),
            run_count: self.run_count,
            queued_for: self.queued_for.clone(),
            anchor_at: self.anchor_at.clone(),
            last_run_at: self.last_run_at.clone(),
            created_at: self.created_at.clone(),
            updated_at: self.updated_at.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TabScheduleRun {
    pub id: String,
    pub schedule_id: String,
    pub tab_id: String,
    pub scheduled_for: String,
    pub fired_at: String,
    /// pending | sent | queued | skipped_busy | missed | failed
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// schedule | catch_up | manual
    pub trigger: String,
}

/// 契约里的一条定时：存储字段 + 摘要 + 最近运行。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TabScheduleView {
    #[serde(flatten)]
    pub schedule: TabSchedule,
    pub active: bool,
    pub summary: String,
    pub recent_runs: Vec<TabScheduleRun>,
}

/// 新建 / 修改。修改时不看目标标签相关字段。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetTabScheduleRequest {
    #[serde(default)]
    pub tab_id: Option<String>,
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default)]
    pub tab_title: Option<String>,
    #[serde(default)]
    pub tab_kind: Option<TabKind>,
    #[serde(default)]
    pub pane_id: Option<String>,
    #[serde(default)]
    pub project_path: Option<String>,
    #[serde(default)]
    pub cli_tool: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    pub prompt: String,
    pub rule: ScheduleRule,
    #[serde(default)]
    pub options: ScheduleOptions,
    #[serde(default)]
    pub enabled: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TabScheduleFire {
    pub run_id: String,
    pub schedule_id: String,
    pub tab_id: String,
    pub pane_id: Option<String>,
    pub tab_kind: TabKind,
    pub prompt: String,
}
