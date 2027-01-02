//! Shared production entry points for durable updates and explicit worker reports.
//! Both MCP handlers use these paths, so regression tests exercise persistence,
//! automatic notification, payload overrides and delivery together.
use super::*;

pub fn update_binding_and_notify(
    runtime: CollabCtx,
    id: &str,
    request: UpdateTaskBindingRequest,
) -> cc_panes_core::utils::AppResult<TaskBinding> {
    let (old_revision, binding) = runtime
        .task_binding_service
        .update_returning_previous_report_revision(id, request)?;
    if old_revision != Some(binding.report_revision)
        && matches!(
            binding.status,
            TaskBindingStatus::Completed | TaskBindingStatus::Failed
        )
    {
        let worker = binding.clone();
        tokio::spawn(async move {
            let _ = send_worker_report_to_leader_with_attempt(runtime, worker, 0).await;
        });
    }
    Ok(binding)
}

pub async fn report(runtime: CollabCtx, mut params: McpReportToLeaderParams) -> LeaderReportResult {
    if let Some(result) = params.result.take() {
        if let Err(error) = super::workflow_tools::store_validated_result(
            &runtime.task_binding_service,
            &params.worker_id,
            result,
        ) {
            return LeaderReportResult::skipped(format!("invalid result: {error}"));
        }
    }
    let mut worker = match runtime.task_binding_service.get(&params.worker_id) {
        Ok(Some(binding)) => binding,
        Ok(None) => return LeaderReportResult::skipped("worker not found"),
        Err(error) => {
            return LeaderReportResult::skipped(format!("failed to load worker: {error}"))
        }
    };
    let explicit_result = params.status.is_some() || params.summary.is_some();
    if let Some(status) = params.status {
        match status.parse::<TaskBindingStatus>() {
            Ok(status) => worker.status = status,
            Err(error) => return LeaderReportResult::skipped(format!("invalid status: {error}")),
        }
    }
    if let Some(summary) = params.summary {
        worker.completion_summary = Some(summary);
    }
    // 没有 parent 的顶层任务：报告发不到任何 leader（投递会以「no parent」跳过），
    // 状态 / 摘要必须先落库，否则 report_to_leader(status=completed) 之后绑定仍是 running。
    if worker.parent_id.is_none() && explicit_result {
        if let Err(error) = runtime.task_binding_service.update(
            &worker.id,
            UpdateTaskBindingRequest {
                status: Some(worker.status.clone()),
                completion_summary: worker.completion_summary.clone(),
                ..Default::default()
            },
        ) {
            return LeaderReportResult::skipped(format!("failed to persist report: {error}"));
        }
    }
    if params.intent == Some(DeliveryIntent::Inform) {
        let text = workflow_tools::worker_report_line(
            &worker,
            worker.completion_summary.as_deref().unwrap_or_default(),
        );
        return match delivery::inform_parent(&runtime, &worker, &text) {
            Ok(()) => LeaderReportResult::sent(),
            Err(error) => LeaderReportResult::skipped(error),
        };
    }
    send_worker_report_to_leader_with_attempt(runtime, worker, 0).await
}
