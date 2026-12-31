//! Durable outbox shared by desktop and daemon. The live maps are an index;
//! SQLite retains an item while a drain is awaiting a PTY write.
use super::*;
use cc_panes_core::repository::DeliveryRow;
use serde_json::{json, Value};
use std::time::Instant;

pub(super) fn finish(ctx: &CollabCtx, id: &str) {
    if let Err(error) = ctx.task_binding_service.deliveries().finish(id, "queued") {
        warn!(%error,%id,"delivery acknowledgement failed");
    }
}

pub(super) fn pause(ctx: &CollabCtx, target: &str, kind: &str) -> bool {
    match ctx.task_binding_service.deliveries().pause(target, kind) {
        Ok(0) => false,
        Ok(n) => {
            warn!(%target,%kind,n,"delivery paused; use delivery_queue to retry or discard");
            true
        }
        Err(error) => {
            warn!(%target,%error,"delivery pause failed; kept durable rows");
            true
        }
    }
}

pub(super) fn restore(ctx: &CollabCtx) {
    let mut directives = ctx
        .pending_directives
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let mut reports = ctx
        .pending_worker_reports
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let rows = match ctx.task_binding_service.deliveries().list("queued") {
        Ok(rows) => rows,
        Err(error) => {
            warn!(%error,"could not load delivery queue");
            return;
        }
    };
    directives.clear();
    reports.clear();
    for row in rows {
        let result = match row.kind.as_str() {
            "directive" => serde_json::from_str::<PendingDirective>(&row.body).map(|item| {
                directives.entry(row.target.clone()).or_default().push(item);
            }),
            "report" => serde_json::from_str::<PendingWorkerReport>(&row.body).map(|item| {
                reports.entry(row.target.clone()).or_default().push(item);
            }),
            _ => continue,
        };
        if let Err(error) = result {
            warn!(%error,id=%row.id,"invalid delivery row");
        }
    }
}

pub(super) fn inform(
    ctx: &CollabCtx,
    target: &str,
    sender: &str,
    message: &str,
) -> Result<(), String> {
    ctx.task_binding_service.deliveries().put(
        &uuid::Uuid::new_v4().to_string(),
        target,
        "inform",
        &json!({"sender":sender,"message":message}),
        &[],
    )
}

#[derive(serde::Deserialize, schemars::JsonSchema)]
pub struct DeliveryParams {
    /// list 查看暂停项，inbox 查看静默通知，retry 重投，discard 丢弃，ack 确认通知。
    action: String,
    /// retry、discard、ack 必填。
    id: Option<String>,
}

pub(super) async fn manage(
    state: &AppState,
    p: DeliveryParams,
    extensions: &Extensions,
) -> Result<Value, String> {
    let ctx = CollabCtx::from_app_state(state);
    let store = ctx.task_binding_service.deliveries();
    if caller_guest_from_extensions(extensions).is_some() {
        return Err("访客不能管理投递".into());
    }
    let caller = if caller_launch_id_from_extensions(extensions).is_some() {
        Some(resolve_caller_session_id(state, extensions)?)
    } else {
        None
    };
    if caller.is_some() && !matches!(p.action.as_str(), "inbox" | "ack") {
        return Err("请由用户通过 cc-panes-ctl 管理暂停投递".into());
    }
    let bucket = match p.action.as_str() {
        "inbox" | "ack" => "inbox",
        "list" | "retry" | "discard" => "paused",
        _ => return Err("unknown delivery action".into()),
    };
    let mut rows = store.list(bucket)?;
    rows.retain(|r| caller.as_ref().is_none_or(|id| id == &r.target));
    if matches!(p.action.as_str(), "list" | "inbox") {
        let items = rows
            .iter()
            .map(|r| {
                let mut item = json!(r);
                let body: Value = serde_json::from_str(&r.body).unwrap_or(Value::Null);
                if bucket == "inbox" {
                    item["notice"] = body;
                } else {
                    let text = body["message"].as_str().or_else(|| {
                        body.pointer("/worker/completionSummary")
                            .and_then(Value::as_str)
                    });
                    item["preview"] = json!(text
                        .unwrap_or_default()
                        .chars()
                        .take(160)
                        .collect::<String>());
                }
                item
            })
            .collect::<Vec<_>>();
        return Ok(json!({"items":items}));
    }
    let row = rows
        .into_iter()
        .find(|r| Some(&r.id) == p.id.as_ref())
        .ok_or("delivery not found")?;
    if p.action == "retry" {
        retry(ctx.clone(), row).await?;
    } else if !store.finish(&row.id, bucket)? {
        return Err("delivery already resolved".into());
    }
    Ok(json!({"success":true}))
}

pub async fn retry(ctx: CollabCtx, row: DeliveryRow) -> Result<(), String> {
    let service = &ctx.task_binding_service;
    let session = |binding: &str| {
        service
            .get(binding)
            .map_err(|e| e.to_string())?
            .and_then(|b| b.session_id)
            .ok_or_else(|| "binding has no session".to_owned())
    };
    if row.kind == "directive" {
        let mut item: PendingDirective =
            serde_json::from_str(&row.body).map_err(|e| e.to_string())?;
        let target = if let Some(route) = &item.tab_route {
            tab_message_recovery::reroute_session(&ctx, &route.tab_id, "").await?
        } else if !item.worker_binding_id.is_empty() {
            session(&item.worker_binding_id)?
        } else {
            row.target
        };
        ensure_live(&ctx, &target).await?;
        item.worker_session_id = target.clone();
        item.queued_at = Instant::now();
        {
            let mut map = ctx
                .pending_directives
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let queue = map.entry(target.clone()).or_default();
            if queue.len()
                >= cc_panes_core::orchestration::directive_queue::PENDING_DIRECTIVE_MAX_PER_SESSION
            {
                return Err("queue full".into());
            }
            service
                .deliveries()
                .resume(&row.id, &row.id, &target, &item)?;
            queue.push(item);
        }
        flush_pending_directives(ctx, target).await;
    } else {
        let report: PendingWorkerReport =
            serde_json::from_str(&row.body).map_err(|e| e.to_string())?;
        let target = session(report.worker().parent_id.as_deref().ok_or("no parent")?)?;
        ensure_live(&ctx, &target).await?;
        retry_report(&ctx, &row.id, &target, report)?;
        flush_pending_reports(ctx, target).await;
    }
    Ok(())
}

async fn ensure_live(ctx: &CollabCtx, target: &str) -> Result<(), String> {
    match query_directive_session_status(ctx, target).await? {
        None | Some(SessionStatus::Error | SessionStatus::Exited) => {
            Err("目标还不可用，保留暂停项".into())
        }
        _ => Ok(()),
    }
}

fn retry_report(
    ctx: &CollabCtx,
    id: &str,
    target: &str,
    report: PendingWorkerReport,
) -> Result<(), String> {
    let mut map = ctx
        .pending_worker_reports
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let queue = map.entry(target.into()).or_default();
    if queue.len() >= cc_panes_core::orchestration::report_queue::PENDING_REPORT_MAX_PER_LEADER
        || queue.iter().any(|r| r.worker().id == report.worker().id)
    {
        return Err("queue full or worker already queued".into());
    }
    let mut fresh = PendingReportMap::new();
    enqueue_pending_report_at_attempt(
        &mut fresh,
        target,
        report.worker().clone(),
        report.attempt(),
        Instant::now(),
    );
    let item = &fresh[target][0];
    ctx.task_binding_service
        .deliveries()
        .resume(id, item.correlation_id(), target, item)?;
    queue.push(item.clone());
    Ok(())
}

pub(super) fn inform_parent(
    ctx: &CollabCtx,
    worker: &TaskBinding,
    message: &str,
) -> Result<(), String> {
    let parent = worker.parent_id.as_deref().ok_or("worker has no leader")?;
    let target = ctx
        .task_binding_service
        .get(parent)
        .map_err(|e| e.to_string())?
        .and_then(|b| b.session_id)
        .ok_or("leader has no session")?;
    inform(ctx, &target, &worker.id, message)
}
