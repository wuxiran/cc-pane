//! 标签定时任务的 MCP 工具 `tab_schedule`（docs/127 §5）。只改库；到点执行由桌面负责。
use super::tab_messaging::{dispatcher_tab, query_tab_locations_for_enrich, TabLocation};
use super::*;
use cc_panes_core::models::tab_schedule::{SetTabScheduleRequest, TabKind, TabScheduleView};
use cc_panes_core::models::workbench_schedule::{ScheduleOptions, ScheduleRule};
use cc_panes_core::services::TabScheduleService;
use serde_json::{json, Value};

#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", default)]
pub struct McpTabScheduleParams {
    /// set（默认：建或改）| list | pause | resume | delete | run（马上跑一次）
    action: Option<String>,
    /// 目标标签（list_panes 的 tabs[].id）；不传 = 你自己的标签。list 传 "*" = 全部
    tab_id: Option<String>,
    /// 要改 / 暂停 / 恢复 / 删 / 跑的定时 id（set 不传 = 新建）
    schedule_id: Option<String>,
    /// set 必填：到点发进标签的话；纯 shell 标签里会当命令执行
    prompt: Option<String>,
    /// 可选名字
    name: Option<String>,
    /// set 必填，同 workbench_set_schedule 的 rule：{"kind":"interval","every":30,"unit":"minutes"} |
    /// {"kind":"daily","times":["09:00"]} | {"kind":"weekly","days":[1,3],"times":["10:00"]}（0=周日）|
    /// {"kind":"monthly","day":1,"times":["09:00"]} | {"kind":"once","at":"2026-12-20T10:30"} |
    /// {"kind":"cron","expr":"*/15 9-18 * * 1-5"}
    rule: Option<Value>,
    /// 可选：window{start,end} / startDate / endDate / maxRuns / missed(catch_up|skip) / overlap(skip|queue)
    options: Option<Value>,
    /// set 时是否启用（默认启用 / 保持原样）
    enabled: Option<bool>,
}

type ToolResult<T> = std::result::Result<T, String>;

fn text(value: Option<String>) -> Option<String> {
    value
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

fn brief(view: &TabScheduleView) -> Value {
    let schedule = &view.schedule;
    json!({
        "id": schedule.id,
        "tabId": schedule.tab_id,
        "tabTitle": schedule.tab_title,
        "name": schedule.name,
        "prompt": schedule.prompt,
        "summary": view.summary,
        "rule": schedule.rule,
        "options": schedule.options,
        "enabled": schedule.enabled,
        "active": view.active,
        "tabClosed": schedule.closed_at.is_some(),
        "nextRunAt": schedule.next_run_at,
        "runCount": schedule.run_count,
        "lastRuns": view.recent_runs.iter().map(|run| json!({
            "at": run.fired_at,
            "status": run.status,
            "detail": run.detail,
        })).collect::<Vec<_>>(),
    })
}

/// 目标标签 → 新建请求里的标签字段。
fn target_request(
    location: &TabLocation,
    prompt: String,
    rule: ScheduleRule,
) -> ToolResult<SetTabScheduleRequest> {
    let tab = &location.tab;
    let kind = match tab.content_type.as_deref().unwrap_or("terminal") {
        "terminal" => TabKind::Terminal,
        "agent-chat" => TabKind::AgentChat,
        other => {
            return Err(format!(
                "tab '{}' 不是终端或 Agent 对话（contentType={other}），不能挂定时",
                tab.id
            ))
        }
    };
    Ok(SetTabScheduleRequest {
        tab_id: Some(tab.id.clone()),
        session_id: tab.session_id.clone(),
        tab_title: tab.title.clone(),
        tab_kind: Some(kind),
        pane_id: None,
        project_path: tab.project_path.clone(),
        cli_tool: tab.cli_tool.clone(),
        name: None,
        prompt,
        rule,
        options: ScheduleOptions::default(),
        enabled: None,
    })
}

/// 改已有的一条：没给的字段保持原样。
fn edit(
    service: &TabScheduleService,
    id: &str,
    params: McpTabScheduleParams,
) -> ToolResult<TabScheduleView> {
    let current = service.get(id).map_err(|error| error.to_string())?.schedule;
    let request = SetTabScheduleRequest {
        tab_id: None,
        session_id: None,
        tab_title: None,
        tab_kind: None,
        pane_id: None,
        project_path: None,
        cli_tool: None,
        name: params.name.or(current.name),
        prompt: params.prompt.unwrap_or(current.prompt),
        rule: match params.rule {
            Some(rule) => parse_rule(rule)?,
            None => current.rule,
        },
        options: match params.options {
            Some(options) => parse_options(Some(options))?,
            None => current.options,
        },
        enabled: params.enabled,
    };
    service
        .update(id, request)
        .map_err(|error| error.to_string())
}

fn parse_rule(raw: Value) -> ToolResult<ScheduleRule> {
    serde_json::from_value(raw).map_err(|error| format!("rule 无效：{error}"))
}

fn parse_options(raw: Option<Value>) -> ToolResult<ScheduleOptions> {
    match raw {
        None | Some(Value::Null) => Ok(ScheduleOptions::default()),
        Some(raw) => serde_json::from_value(raw).map_err(|error| format!("options 无效：{error}")),
    }
}

/// 已经知道目标标签（或不需要）之后的全部逻辑，不碰前端，便于测试。
fn apply(
    service: &TabScheduleService,
    action: &str,
    params: McpTabScheduleParams,
    target: Option<&TabLocation>,
) -> ToolResult<Value> {
    let id = text(params.schedule_id.clone());
    let need_id = || {
        id.clone()
            .ok_or_else(|| format!("{action} 需要 scheduleId"))
    };
    let view = match action {
        "set" => match id {
            Some(id) => edit(service, &id, params)?,
            None => {
                let target = target.ok_or("没有找到目标标签")?;
                let prompt = params.prompt.ok_or("set 需要 prompt")?;
                let rule = parse_rule(params.rule.ok_or("set 需要 rule")?)?;
                let mut request = target_request(target, prompt, rule)?;
                request.name = params.name;
                request.options = parse_options(params.options)?;
                request.enabled = params.enabled;
                service
                    .create(request, "agent")
                    .map_err(|error| error.to_string())?
            }
        },
        "pause" | "resume" => service
            .set_enabled(&need_id()?, action == "resume")
            .map_err(|error| error.to_string())?,
        "run" => service
            .run_now(&need_id()?)
            .map_err(|error| error.to_string())?,
        "delete" => {
            let id = need_id()?;
            service.delete(&id).map_err(|error| error.to_string())?;
            return Ok(json!({ "deleted": id }));
        }
        "list" => {
            let tab = target.map(|target| target.tab.id.as_str());
            let list = service.list(tab, None).map_err(|error| error.to_string())?;
            return Ok(json!({ "schedules": list.iter().map(brief).collect::<Vec<_>>() }));
        }
        other => {
            return Err(format!(
                "未知 action '{other}'（可选 set/list/pause/resume/delete/run）"
            ))
        }
    };
    Ok(json!({ "schedule": brief(&view) }))
}

#[tool_router(router = tab_schedule_tool_router, vis = "pub")]
impl McpToolHandler {
    /// 给终端标签或 Agent 对话标签挂定时：到点把 prompt 发进这个标签。不传 tabId = 你自己的标签，可用来定时叫醒自己。
    /// action=set|list|pause|resume|delete|run；规则支持每隔 N 分/时、每天、每周几、每月第 N 天、一次、cron。标签关闭时定时停下，重开恢复。
    #[tool]
    async fn tab_schedule(
        &self,
        Parameters(mut params): Parameters<McpTabScheduleParams>,
        extensions: Extensions,
    ) -> String {
        let Some(service) = self.state.late_services.tab_schedules.get() else {
            return "错误: tab schedule service unavailable".to_string();
        };
        let action = text(params.action.take()).unwrap_or_else(|| "set".to_string());
        let wants_all = action == "list" && params.tab_id.as_deref() == Some("*");
        let needs_target =
            !wants_all && (action == "list" || (action == "set" && params.schedule_id.is_none()));
        let target = if needs_target {
            match self
                .tab_schedule_target(text(params.tab_id.clone()), &extensions)
                .await
            {
                Ok(target) => Some(target),
                Err(error) => return format!("错误: {error}"),
            }
        } else {
            None
        };
        let result =
            tokio::task::spawn_blocking(move || apply(&service, &action, params, target.as_ref()))
                .await;
        match result {
            Ok(Ok(value)) => value.to_string(),
            Ok(Err(error)) => format!("错误: {error}"),
            Err(error) => format!("错误: {error}"),
        }
    }

    async fn tab_schedule_target(
        &self,
        tab_id: Option<String>,
        extensions: &Extensions,
    ) -> ToolResult<TabLocation> {
        let locations = query_tab_locations_for_enrich(self.state.ui.as_ref())
            .await
            .ok_or("CC-Panes 桌面前端未响应，无法确认标签")?;
        let tab_id = match tab_id {
            Some(tab_id) => tab_id,
            None => {
                let caller = self.caller_launch_record(extensions);
                dispatcher_tab(
                    Some(&locations),
                    None,
                    caller_launch_id_from_extensions(extensions).as_deref(),
                    caller.and_then(|record| record.pty_session_id).as_deref(),
                    dispatch_attribution::caller_chat_id_from_extensions(extensions).as_deref(),
                )
                .ok_or("找不到你自己的标签，请用 tabId 指定（list_panes 的 tabs[].id）")?
                .tab_id
            }
        };
        locations
            .into_iter()
            .find(|location| location.tab.id == tab_id)
            .ok_or_else(|| format!("tab '{tab_id}' 不存在（用 list_panes 查看可用的 tabs[].id）"))
    }
}

#[cfg(test)]
#[path = "tab_schedule_tools_tests.rs"]
mod tests;
