mod ai_panel_repo;
mod db;
mod heavy_commands_repo;
mod history_file_repo;
mod history_repo;
mod layout_snapshot_repo;
mod mcp_tool_call_stats_repo;
mod mesh_peer_repo;
mod orchestration_lease_repo;
mod orchestration_writer;
mod plan_repo;
mod project_repo;
mod runner_repo;
mod session_index_repo;
mod session_restore_repo;
pub mod spec_repo;
mod tab_schedule_repo;
mod task_binding_repo;
mod task_queue_repository;
mod todo_repo;
mod usage_stats_repo;
mod workbench_repo;
mod workflow_repo;

#[cfg(test)]
mod follower_matrix;

pub use ai_panel_repo::AiPanelRepository;
#[cfg(test)]
pub(crate) use db::fail_restore_once;
pub use db::{
    daemon_follower_window, parse_drvfs_mounts, Database, DbRead, DbStatement, DbWrite,
    FollowerAccess, FollowerDatabase, FollowerOpenError, FollowerOptions, FollowerReader,
    FollowerStatus, FollowerTx, FollowerWriteError, FromDbAccess, HostPlatform, ReadOnlyReason,
    SchemaPosition, TxOutcome, WhenOlder, DAEMON_FOLLOWER_MIN_SCHEMA_VERSION,
    LATEST_SCHEMA_VERSION,
};
pub use heavy_commands_repo::HeavyCommandsRepository;
pub use history_file_repo::HistoryFileRepository;
pub use history_repo::{HistoryRepository, LaunchRecord, SessionStartedUpsertResult};
pub use layout_snapshot_repo::LayoutSnapshotRepository;
pub use mcp_tool_call_stats_repo::McpToolCallStatsRepository;
pub use mesh_peer_repo::MeshPeerRepository;
pub use orchestration_lease_repo::LeaseRepository;
pub use orchestration_writer::OrchestrationWriter;
pub use plan_repo::PlanRepository;
pub use project_repo::{ProjectIdentityMigrationReport, ProjectRepository};
pub use runner_repo::RunnerRepository;
pub use session_index_repo::SessionIndexRepository;
pub use session_restore_repo::SessionRestoreRepository;
pub use spec_repo::SpecRepository;
pub use tab_schedule_repo::TabScheduleRepository;
pub(crate) use task_binding_repo::{BindingTx, RowExpectation};
pub use task_binding_repo::{DeliveryRow, DeliveryStore, TaskBindingRepository};
pub use task_queue_repository::TaskQueueRepository;
pub use todo_repo::TodoRepository;
pub use usage_stats_repo::UsageStatsRepository;
pub use workbench_repo::WorkbenchRepository;
pub use workflow_repo::{ClaimedTask, WorkflowRepository};
