use super::{desktop_moves_past_window, follower, on_both};
use crate::repository::McpToolCallStatsRepository;

#[test]
fn mcp_tool_call_stats_repository_matrix() {
    on_both(|side| {
        let repo = McpToolCallStatsRepository::new(side.db.clone());
        assert!(repo.get("launch_task").unwrap().is_none(), "{}", side.label);
        repo.record_call("launch_task").unwrap();
        repo.record_call("launch_task").unwrap();
        repo.record_call("list_sessions").unwrap();
        assert_eq!(
            repo.get("launch_task").unwrap().unwrap().0,
            2,
            "{}",
            side.label
        );
        assert_eq!(repo.get("list_sessions").unwrap().unwrap().0, 1);
        let on_disk = McpToolCallStatsRepository::new(side.desktop.clone());
        assert_eq!(
            on_disk.get("launch_task").unwrap().unwrap().0,
            2,
            "{}",
            side.label
        );
    });
}

#[test]
fn mcp_tool_call_stats_follower_write_outside_window_writes_nothing() {
    let side = follower();
    desktop_moves_past_window(&side);
    let repo = McpToolCallStatsRepository::new(side.db.clone());
    let error = repo.record_call("launch_task").unwrap_err();
    assert!(error.contains("DB_SCHEMA_OUT_OF_WINDOW"), "{error}");
    let on_disk = McpToolCallStatsRepository::new(side.desktop.clone());
    assert!(on_disk.get("launch_task").unwrap().is_none());
}
