//! 任务卡之间的连线：流程（flow）/ 关联（related）存在 `workbench_task_links`；
//! 父子（parent）落在子任务的 `parent_id`，走父子操作的同一套校验；接续（follows）只读。
//!
//! 只做显示和 MCP 读写，不做自动化（A 完成后不会自动启动 B）。
use super::{new_link_id, now_string, WorkbenchService};
use crate::models::workbench::{
    CreateWorkbenchLinkRequest, WorkbenchLinkKind, WorkbenchTask, WorkbenchTaskLink,
};
use crate::utils::{AppError, AppResult};
use chrono::Utc;
use std::collections::{HashMap, HashSet};

/// 推导连线（父子 / 接续）的 id 前缀。
pub const PARENT_LINK_PREFIX: &str = "parent:";
pub const FOLLOWS_LINK_PREFIX: &str = "follows:";

/// 推导连线的 `createdBy`。
pub const DERIVED_CREATED_BY: &str = "system";

fn same_pair(link: &WorkbenchTaskLink, from: &str, to: &str, kind: WorkbenchLinkKind) -> bool {
    if link.kind != kind {
        return false;
    }
    (link.from == from && link.to == to)
        || (kind.is_undirected() && link.from == to && link.to == from)
}

/// `to` 沿流程线能不能走到 `from`（能 = 再连 from→to 会成环）。
fn flow_reaches(links: &[WorkbenchTaskLink], start: &str, goal: &str) -> bool {
    let mut next: HashMap<&str, Vec<&str>> = HashMap::new();
    for link in links.iter().filter(|l| l.kind == WorkbenchLinkKind::Flow) {
        next.entry(link.from.as_str())
            .or_default()
            .push(link.to.as_str());
    }
    let mut seen: HashSet<&str> = HashSet::new();
    let mut stack = vec![start];
    while let Some(at) = stack.pop() {
        if at == goal {
            return true;
        }
        if seen.insert(at) {
            stack.extend(next.get(at).into_iter().flatten().copied());
        }
    }
    false
}

/// 由任务的 `parent_id` / `follows_id` 推导出的连线。
pub fn derived_links(tasks: &[WorkbenchTask]) -> Vec<WorkbenchTaskLink> {
    let known: HashSet<&str> = tasks.iter().map(|task| task.id.as_str()).collect();
    let mut links = Vec::new();
    for task in tasks {
        if let Some(parent) = task.parent_id.as_deref().filter(|id| known.contains(id)) {
            links.push(WorkbenchTaskLink {
                id: format!("{PARENT_LINK_PREFIX}{}", task.id),
                from: parent.to_string(),
                to: task.id.clone(),
                kind: WorkbenchLinkKind::Parent,
                created_at: task.created_at.clone(),
                created_by: DERIVED_CREATED_BY.to_string(),
            });
        }
        if let Some(prev) = task.follows_id.as_deref().filter(|id| known.contains(id)) {
            links.push(WorkbenchTaskLink {
                id: format!("{FOLLOWS_LINK_PREFIX}{}", task.id),
                from: prev.to_string(),
                to: task.id.clone(),
                kind: WorkbenchLinkKind::Follows,
                created_at: task.created_at.clone(),
                created_by: DERIVED_CREATED_BY.to_string(),
            });
        }
    }
    links
}

fn readonly_follows() -> AppError {
    AppError::coded(
        "WORKBENCH_LINK_READONLY",
        "follows links come from splitting a session and cannot be drawn or removed by hand",
    )
}

fn link_not_found(id: &str) -> AppError {
    AppError::coded("WORKBENCH_LINK_NOT_FOUND", format!("link not found: {id}"))
}

fn normalize_created_by(created_by: &str) -> String {
    if created_by == "mcp" { "mcp" } else { "user" }.to_string()
}

impl WorkbenchService {
    /// 手动连线（流程 / 关联），不含推导的父子 / 接续。
    pub fn list_links(&self) -> AppResult<Vec<WorkbenchTaskLink>> {
        self.repo.list_links()
    }

    /// 完整连线：手动连线 + 由 `parent_id` / `follows_id` 推导的父子 / 接续。
    pub fn all_links(&self) -> AppResult<Vec<WorkbenchTaskLink>> {
        let tasks = self.repo.list_tasks(true)?;
        let mut links = self.repo.list_links()?;
        links.extend(derived_links(&tasks));
        Ok(links)
    }

    /// 连一条线。`created_by`：`user` | `mcp`。
    pub fn create_link(
        &self,
        request: CreateWorkbenchLinkRequest,
        created_by: &str,
    ) -> AppResult<WorkbenchTaskLink> {
        let link = {
            let _guard = self.lock();
            self.create_link_locked(&request, &normalize_created_by(created_by))?
        };
        self.emit_changed(Some(&link.to));
        Ok(link)
    }

    fn create_link_locked(
        &self,
        request: &CreateWorkbenchLinkRequest,
        created_by: &str,
    ) -> AppResult<WorkbenchTaskLink> {
        let from = request.from.trim();
        let to = request.to.trim();
        if from == to {
            return Err(AppError::coded(
                "WORKBENCH_LINK_SELF",
                "a task cannot be linked to itself",
            ));
        }
        self.require_task(from)?;
        let mut child = self.require_task(to)?;
        let now = Utc::now();
        match request.kind {
            WorkbenchLinkKind::Follows => Err(readonly_follows()),
            WorkbenchLinkKind::Parent => {
                if child.parent_id.as_deref() == Some(from) {
                    return Err(AppError::coded(
                        "WORKBENCH_LINK_DUPLICATE",
                        "this parent link already exists",
                    ));
                }
                self.check_parent(Some(&child), from)?;
                child.parent_id = Some(from.to_string());
                child.updated_at = now_string(now);
                self.repo.upsert_task(&child)?;
                self.add_event(
                    to,
                    now,
                    "decision",
                    created_by,
                    "",
                    Some("parent_set"),
                    None,
                )?;
                Ok(WorkbenchTaskLink {
                    id: format!("{PARENT_LINK_PREFIX}{to}"),
                    from: from.to_string(),
                    to: to.to_string(),
                    kind: WorkbenchLinkKind::Parent,
                    created_at: child.created_at,
                    created_by: DERIVED_CREATED_BY.to_string(),
                })
            }
            kind => {
                let links = self.repo.list_links()?;
                if links.iter().any(|link| same_pair(link, from, to, kind)) {
                    return Err(AppError::coded(
                        "WORKBENCH_LINK_DUPLICATE",
                        "this link already exists",
                    ));
                }
                if kind == WorkbenchLinkKind::Flow && flow_reaches(&links, to, from) {
                    return Err(AppError::coded(
                        "WORKBENCH_LINK_CYCLE",
                        "this flow link would create a cycle",
                    ));
                }
                let link = WorkbenchTaskLink {
                    id: new_link_id(),
                    from: from.to_string(),
                    to: to.to_string(),
                    kind,
                    created_at: now_string(now),
                    created_by: created_by.to_string(),
                };
                self.repo.insert_link(&link)?;
                Ok(link)
            }
        }
    }

    /// 按 id 找一条线（含推导的父子 / 接续）。
    fn find_link(&self, id: &str) -> AppResult<Option<WorkbenchTaskLink>> {
        Ok(self.all_links()?.into_iter().find(|link| link.id == id))
    }

    /// 删一条线。父子线 = 清掉子任务的 `parent_id`；接续线只读。返回是否删掉了。
    pub fn delete_link(&self, id: &str) -> AppResult<bool> {
        let removed = {
            let _guard = self.lock();
            self.delete_link_locked(id)?
        };
        if let Some(link) = removed.as_ref() {
            self.emit_changed(Some(&link.to));
        }
        Ok(removed.is_some())
    }

    fn delete_link_locked(&self, id: &str) -> AppResult<Option<WorkbenchTaskLink>> {
        let Some(link) = self.find_link(id)? else {
            return Ok(None);
        };
        match link.kind {
            WorkbenchLinkKind::Follows => Err(readonly_follows()),
            WorkbenchLinkKind::Parent => {
                let now = Utc::now();
                let mut child = self.require_task(&link.to)?;
                child.parent_id = None;
                child.updated_at = now_string(now);
                self.repo.upsert_task(&child)?;
                self.add_event(
                    &link.to,
                    now,
                    "decision",
                    "user",
                    "",
                    Some("parent_cleared"),
                    None,
                )?;
                Ok(Some(link))
            }
            _ => Ok(self.repo.delete_link(id)?.then_some(link)),
        }
    }

    /// 按两端 + 种类删线（MCP `unlink` 不知道 id 时用）。关联线不分方向。
    pub fn delete_link_between(
        &self,
        from: &str,
        to: &str,
        kind: WorkbenchLinkKind,
    ) -> AppResult<bool> {
        let id = self
            .all_links()?
            .into_iter()
            .find(|link| same_pair(link, from.trim(), to.trim(), kind))
            .map(|link| link.id);
        match id {
            Some(id) => self.delete_link(&id),
            None => Ok(false),
        }
    }

    /// 改线的种类（流程 / 父子 / 关联互换）。新种类校验不过时原线保持不变。
    pub fn update_link_kind(
        &self,
        id: &str,
        kind: WorkbenchLinkKind,
    ) -> AppResult<WorkbenchTaskLink> {
        let link = {
            let _guard = self.lock();
            let old = self.find_link(id)?.ok_or_else(|| link_not_found(id))?;
            if old.kind == WorkbenchLinkKind::Follows || kind == WorkbenchLinkKind::Follows {
                return Err(readonly_follows());
            }
            if old.kind == kind {
                return Ok(old);
            }
            self.delete_link_locked(id)?;
            let request = CreateWorkbenchLinkRequest {
                from: old.from.clone(),
                to: old.to.clone(),
                kind,
            };
            let created_by = if old.created_by == DERIVED_CREATED_BY {
                "user"
            } else {
                old.created_by.as_str()
            };
            match self.create_link_locked(&request, created_by) {
                Ok(link) => link,
                Err(error) => {
                    self.restore_link(&old)?;
                    return Err(error);
                }
            }
        };
        self.emit_changed(Some(&link.to));
        Ok(link)
    }

    /// 改种类失败时把原线放回去。
    fn restore_link(&self, old: &WorkbenchTaskLink) -> AppResult<()> {
        if old.kind == WorkbenchLinkKind::Parent {
            let mut child = self.require_task(&old.to)?;
            child.parent_id = Some(old.from.clone());
            return self.repo.upsert_task(&child);
        }
        self.repo.insert_link(old)
    }

    /// 合并：`source` 上的连线改挂到 `target`，去掉自环和重复。调用方持锁。
    pub(super) fn rewrite_links_for_merge(&self, source: &str, target: &str) -> AppResult<()> {
        let links = self.repo.list_links()?;
        let (touched, mut kept): (Vec<_>, Vec<_>) = links
            .into_iter()
            .partition(|link| link.from == source || link.to == source);
        for mut link in touched {
            self.repo.delete_link(&link.id)?;
            if link.from == source {
                link.from = target.to_string();
            }
            if link.to == source {
                link.to = target.to_string();
            }
            if link.from == link.to
                || kept
                    .iter()
                    .any(|other| same_pair(other, &link.from, &link.to, link.kind))
            {
                continue;
            }
            self.repo.insert_link(&link)?;
            kept.push(link);
        }
        Ok(())
    }
}
