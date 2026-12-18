//! 工作台卡片定时的 MCP 工具：`workbench_set_schedule`（建 / 改 / 暂停 / 恢复 / 删 / 清空）。
//!
//! 读走 `workbench_get_task` / `workbench_list_tasks`（`schedules[]`）。到点触发要桌面前端开终端，
//! 这里只改规则，不提供「立即运行」。
use super::*;
use cc_panes_core::models::workbench_schedule::{
    ScheduleOptions, ScheduleRule, SetWorkbenchScheduleRequest, ThreadSchedule,
};
use serde_json::{json, Value};

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct McpWorkbenchScheduleParams {
    /// 任务 id；不传 = 调用方会话当前所在的那张卡
    #[serde(default)]
    task_id: Option<String>,
    /// set（默认：建或改）| pause | resume | delete | clear（删掉这张卡的全部定时）
    #[serde(default)]
    action: Option<String>,
    /// 要改 / 暂停 / 恢复 / 删的定时 id（set 不传 = 新建）
    #[serde(default)]
    schedule_id: Option<String>,
    /// set 必填。按 kind：
    /// {"kind":"interval","every":30,"unit":"minutes"|"hours","days":[1,2,3,4,5]} |
    /// {"kind":"daily","times":["09:00","14:00"]} |
    /// {"kind":"weekly","days":[1,3],"times":["10:00"]}（0=周日…6=周六）|
    /// {"kind":"monthly","day":1,"times":["09:00"]} |
    /// {"kind":"once","at":"2026-12-20T10:30"}（本地时间或 RFC 3339）|
    /// {"kind":"cron","expr":"*/15 9-18 * * 1-5"}（5 字段，本地时区）
    #[serde(default)]
    rule: Option<Value>,
    /// 可选：{"window":{"start":"09:00","end":"18:00"},"startDate":"2026-12-20","endDate":"2027-01-31",
    /// "maxRuns":10,"missed":"catch_up"|"skip","overlap":"skip"|"queue"|"new_session"}
    #[serde(default)]
    options: Option<Value>,
    /// 每次发的话；不传 = 卡的目标 / 第一句话
    #[serde(default)]
    prompt: Option<String>,
    /// set 时是否启用（默认启用 / 保持原样）
    #[serde(default)]
    enabled: Option<bool>,
}

/// `workbench_list_tasks` brief 与本工具返回用的定时摘要。
pub fn schedules_brief(schedules: &[ThreadSchedule]) -> Vec<Value> {
    schedules
        .iter()
        .map(|entry| {
            json!({
                "id": entry.schedule.id,
                "summary": entry.summary,
                "rule": entry.schedule.rule,
                "options": entry.schedule.options,
                "enabled": entry.schedule.enabled,
                "nextRunAt": entry.schedule.next_run_at,
                "runCount": entry.schedule.run_count,
                "lastRuns": entry.recent_runs.iter().map(|run| json!({
                    "at": run.fired_at,
                    "status": run.status,
                    "sessionId": run.session_id,
                })).collect::<Vec<_>>(),
            })
        })
        .collect()
}

fn parse_rule(raw: Option<Value>) -> Result<ScheduleRule, String> {
    let raw = raw.ok_or_else(|| "set 需要 rule".to_string())?;
    serde_json::from_value(raw).map_err(|error| format!("rule 无效：{error}"))
}

fn parse_options(raw: Option<Value>) -> Result<ScheduleOptions, String> {
    match raw {
        None | Some(Value::Null) => Ok(ScheduleOptions::default()),
        Some(raw) => serde_json::from_value(raw).map_err(|error| format!("options 无效：{error}")),
    }
}

fn require_id(id: Option<String>, action: &str) -> Result<String, String> {
    id.filter(|id| !id.trim().is_empty())
        .ok_or_else(|| format!("{action} 需要 scheduleId"))
}

#[tool_router(router = workbench_schedule_tool_router, vis = "pub")]
impl McpToolHandler {
    /// 给工作台任务卡设定时：到点把 prompt 发进卡上空闲的会话，没有就在卡的工作空间用卡的 CLI 开新会话。
    /// action=set|pause|resume|delete|clear；规则支持每隔 N 分/时、每天、每周几、每月第 N 天、一次、cron。
    #[tool]
    async fn workbench_set_schedule(
        &self,
        Parameters(params): Parameters<McpWorkbenchScheduleParams>,
        extensions: Extensions,
    ) -> String {
        let service = match self.state.late_services.workbench.get() {
            Some(service) => service,
            None => return "错误: workbench service unavailable".to_string(),
        };
        let caller_session = self
            .caller_launch_record(&extensions)
            .and_then(|record| record.pty_session_id);
        let result = tokio::task::spawn_blocking(move || {
            let task_id = match params.task_id.filter(|id| !id.trim().is_empty()) {
                Some(id) => id,
                None => {
                    let session = caller_session.ok_or_else(|| {
                        "需要 taskId（调用方不是 CC-Panes 管理的会话）".to_string()
                    })?;
                    service
                        .task_id_of_session(&session)
                        .map_err(|error| error.to_string())?
                        .ok_or_else(|| "你的会话当前不属于任何任务".to_string())?
                }
            };
            let action = params.action.as_deref().unwrap_or("set");
            let thread = match action {
                "set" => service.set_schedule(
                    &task_id,
                    SetWorkbenchScheduleRequest {
                        id: params.schedule_id,
                        rule: parse_rule(params.rule)?,
                        options: parse_options(params.options)?,
                        prompt: params.prompt,
                        enabled: params.enabled,
                    },
                ),
                "pause" | "resume" => service.set_schedule_enabled(
                    &task_id,
                    &require_id(params.schedule_id, action)?,
                    action == "resume",
                ),
                "delete" => {
                    service.delete_schedule(&task_id, &require_id(params.schedule_id, action)?)
                }
                "clear" => service.clear_schedules(&task_id),
                other => {
                    return Err(format!(
                        "未知 action '{other}'（可选 set/pause/resume/delete/clear）"
                    ))
                }
            }
            .map_err(|error| error.to_string())?;
            Ok::<Value, String>(json!({
                "taskId": thread.id,
                "title": thread.title,
                "schedules": schedules_brief(&thread.schedules),
            }))
        })
        .await;
        match result {
            Ok(Ok(value)) => value.to_string(),
            Ok(Err(error)) => format!("错误: {error}"),
            Err(error) => format!("错误: {error}"),
        }
    }
}

#[cfg(test)]
#[path = "workbench_schedule_tools_tests.rs"]
mod tests;
