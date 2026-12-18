//! 画布连线的 MCP 部分：`canvas_get` / `canvas_edit` 回包里补 `links`，`canvas_edit` 的
//! `link` / `unlink` 直接走工作台服务（连线存在后端，不在前端画布本里）。
//!
//! 连线种类：flow（流程，A 完成后做 B，有向）、parent（父子，A 是 B 的父任务）、
//! related（关联，无向）、follows（接续，拆出的任务紧接原任务，只读）。
use cc_panes_core::models::workbench::{
    CreateWorkbenchLinkRequest, ListWorkbenchTasksQuery, WorkbenchLinkKind, WorkbenchTaskLink,
};
use cc_panes_core::services::WorkbenchService;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// `canvas_edit` 里由后端处理的连线操作。
pub const LINK_OPS: &[&str] = &["link", "unlink"];

/// 解析后的连线操作。
#[derive(Debug, Clone, PartialEq)]
pub enum LinkEdit {
    Link(CreateWorkbenchLinkRequest),
    UnlinkId(String),
    UnlinkBetween {
        from: String,
        to: String,
        kind: WorkbenchLinkKind,
    },
}

fn trimmed(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_string)
}

fn parse_kind(
    raw: Option<&str>,
    default: Option<WorkbenchLinkKind>,
) -> Result<WorkbenchLinkKind, String> {
    match trimmed(raw) {
        Some(text) => WorkbenchLinkKind::parse(&text).ok_or_else(|| {
            format!("错误: 未知连线种类 `{text}`，可用: flow / parent / related / follows")
        }),
        None => default.ok_or_else(|| "错误: 需要 kind".to_string()),
    }
}

/// 校验 `link` / `unlink` 参数。`link` 的 kind 缺省为 flow。
pub fn parse_link_edit(
    op: &str,
    from: Option<&str>,
    to: Option<&str>,
    kind: Option<&str>,
    link_id: Option<&str>,
) -> Result<LinkEdit, String> {
    match op {
        "link" => {
            let from = trimmed(from).ok_or("错误: link 需要 from（任务 id）")?;
            let to = trimmed(to).ok_or("错误: link 需要 to（任务 id）")?;
            let kind = parse_kind(kind, Some(WorkbenchLinkKind::Flow))?;
            if kind == WorkbenchLinkKind::Follows {
                return Err("错误: follows（接续）只读，由拆出任务产生，不能手动连".to_string());
            }
            Ok(LinkEdit::Link(CreateWorkbenchLinkRequest {
                from,
                to,
                kind,
            }))
        }
        "unlink" => {
            if let Some(id) = trimmed(link_id) {
                return Ok(LinkEdit::UnlinkId(id));
            }
            match (trimmed(from), trimmed(to)) {
                (Some(from), Some(to)) => Ok(LinkEdit::UnlinkBetween {
                    from,
                    to,
                    kind: parse_kind(kind, None)
                        .map_err(|_| "错误: unlink 按两端删时需要 kind".to_string())?,
                }),
                _ => Err("错误: unlink 需要 linkId，或 from + to + kind".to_string()),
            }
        }
        _ => Err(format!("错误: 不是连线操作 `{op}`")),
    }
}

/// 一条连线的 MCP 形态：`{id, from:{id,title}, to:{id,title}, kind, createdBy}`。
pub fn link_json(link: &WorkbenchTaskLink, titles: &HashMap<String, String>) -> Value {
    let end = |id: &str| json!({ "id": id, "title": titles.get(id).cloned().unwrap_or_default() });
    json!({
        "id": link.id,
        "from": end(&link.from),
        "to": end(&link.to),
        "kind": link.kind,
        "createdBy": link.created_by,
    })
}

/// 回包里画布卡片的任务 id 与标题（解析不了就是 `None`）。
fn sheet_cards(reply: &Value) -> Option<HashMap<String, String>> {
    let cards = reply.get("sheet")?.get("cards")?.as_array()?;
    Some(
        cards
            .iter()
            .filter_map(|card| {
                let id = card.get("taskId")?.as_str()?;
                let title = card
                    .get("title")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                Some((id.to_string(), title.to_string()))
            })
            .collect(),
    )
}

/// 给画布摘要补上 `links`：至少一端在这张画布上的全部连线（含推导的父子 / 接续）。
/// 回包不是成功的 JSON 对象（错误文本、`ok:false`）时原样返回。
pub fn attach_links(
    reply: &str,
    links: &[WorkbenchTaskLink],
    titles: &HashMap<String, String>,
) -> String {
    let Ok(mut value) = serde_json::from_str::<Value>(reply) else {
        return reply.to_string();
    };
    if value.get("ok").and_then(Value::as_bool) != Some(true) {
        return reply.to_string();
    }
    let cards = sheet_cards(&value);
    let mut titles = titles.clone();
    if let Some(cards) = cards.as_ref() {
        titles.extend(cards.iter().map(|(id, title)| (id.clone(), title.clone())));
    }
    let on_sheet: Option<HashSet<&String>> = cards.as_ref().map(|cards| cards.keys().collect());
    let listed: Vec<Value> = links
        .iter()
        .filter(|link| {
            on_sheet
                .as_ref()
                .is_none_or(|ids| ids.contains(&link.from) || ids.contains(&link.to))
        })
        .map(|link| link_json(link, &titles))
        .collect();
    if let Some(object) = value.as_object_mut() {
        object.insert("links".to_string(), Value::Array(listed));
    }
    value.to_string()
}

/// 读全部连线和任务标题（阻塞，放到 blocking 线程里跑）。
pub fn load_links(
    service: &WorkbenchService,
) -> Result<(Vec<WorkbenchTaskLink>, HashMap<String, String>), String> {
    let links = service.all_links().map_err(|error| error.to_string())?;
    let query = ListWorkbenchTasksQuery {
        include_archived: true,
        ..Default::default()
    };
    let titles = service
        .list_threads(&query)
        .map_err(|error| error.to_string())?
        .into_iter()
        .map(|thread| (thread.id, thread.title))
        .collect();
    Ok((links, titles))
}

/// 执行连线操作，返回 `(结果字段名, 结果值)`。
pub fn apply_link_edit(
    service: &WorkbenchService,
    edit: LinkEdit,
) -> Result<(&'static str, Value), String> {
    match edit {
        LinkEdit::Link(request) => {
            let link = service
                .create_link(request, "mcp")
                .map_err(|error| format!("错误: {error}"))?;
            Ok(("link", serde_json::to_value(link).unwrap_or(Value::Null)))
        }
        LinkEdit::UnlinkId(id) => {
            let removed = service
                .delete_link(&id)
                .map_err(|error| format!("错误: {error}"))?;
            if !removed {
                return Err(format!("错误: 没有这条连线 `{id}`"));
            }
            Ok(("unlinked", Value::String(id)))
        }
        LinkEdit::UnlinkBetween { from, to, kind } => {
            let removed = service
                .delete_link_between(&from, &to, kind)
                .map_err(|error| format!("错误: {error}"))?;
            if !removed {
                return Err(format!(
                    "错误: 没有 {from} → {to} 的 {} 连线",
                    kind.as_str()
                ));
            }
            Ok(("unlinked", json!({ "from": from, "to": to, "kind": kind })))
        }
    }
}

/// 拿到工作台服务后跑一段阻塞代码。
pub async fn with_service<T: Send + 'static>(
    service: Arc<WorkbenchService>,
    task: impl FnOnce(&WorkbenchService) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tokio::task::spawn_blocking(move || task(&service))
        .await
        .map_err(|error| format!("错误: {error}"))?
}

#[cfg(test)]
#[path = "canvas_links_tests.rs"]
mod tests;
