use super::*;
use cc_panes_core::models::ManagedSessionRoot;
use cc_panes_core::services::terminal_service::SessionStatus;
use cc_panes_core::services::{SessionStatusInfo, SystemStatsService};
use std::sync::Arc;

fn status(session_id: &str, status: SessionStatus, pid: Option<u32>) -> SessionStatusInfo {
    SessionStatusInfo {
        session_id: session_id.to_string(),
        status,
        status_source: None,
        last_output_at: 0,
        pid,
        exit_code: None,
        current_tool_name: None,
        current_tool_use_id: None,
        current_tool_summary: None,
        updated_at: 0,
        osc_progress: None,
        resource_policy: None,
        job_memory_warning: None,
        runtime_kind: None,
        wsl_distro: None,
        heavy_queue: None,
    }
}

#[tokio::test]
async fn get_system_stats_returns_expected_structure_and_memory_range() {
    let started = std::time::Instant::now();
    let stats = get_system_stats_from(Arc::new(SystemStatsService::new()))
        .await
        .expect("system stats command should succeed");
    println!(
        "system stats command sample: {} us",
        started.elapsed().as_micros()
    );

    assert!(stats.cpu_percent.is_finite());
    assert!((0.0..=100.0).contains(&stats.cpu_percent));
    assert!(stats.mem_total > 0);
    assert!(stats.mem_used <= stats.mem_total);

    let json = serde_json::to_value(stats).expect("serialize system stats");
    assert!(json.get("cpuPercent").is_some());
    assert!(json.get("memUsed").is_some());
    assert!(json.get("memTotal").is_some());
}

#[test]
fn resource_tree_command_uses_only_live_terminal_pid_ledger_entries() {
    let roots = session_roots(vec![
        status("live", SessionStatus::Thinking, Some(42)),
        status("exited", SessionStatus::Exited, Some(43)),
        status("missing-pid", SessionStatus::Idle, None),
    ]);

    assert_eq!(
        roots,
        vec![ManagedSessionRoot {
            session_id: "live".to_string(),
            root_pid: 42,
            runtime_kind: None,
            wsl_distro: None,
            wsl_scope: false,
        }]
    );
}
