pub mod acp_chat_service;
mod acp_client_ops;
pub mod acp_engine;
pub mod pending_approval;
pub mod process_guard;
pub mod web_companion;
pub use acp_chat_service::edits::UndoAcpFileEdit;
pub use acp_chat_service::journal::{EventPage, RunFilter, RunPage};
pub use acp_chat_service::remote as acp_remote;
pub use acp_chat_service::{
    AcpChatEvent, AcpChatPhase, AcpChatService, AcpChatSnapshot, AcpLaunchSpec, ChatEventStream,
    ChatGoal, GoalAction, GoalOutcome, PermissionBinding, PromptAnnouncement, RewindOutcome,
    RewindRequest, SteerOutcome, UserPrompt, AUTO_APPROVE_ALL,
};
pub mod agent_edit_service;
mod background_write_gate;
pub use background_write_gate::{
    BackgroundWriteGate, BackgroundWritePermit, BACKGROUND_WRITES_PAUSED,
};
mod fork_review_service;
pub use fork_review_service::ForkReviewService;
mod repository_snapshot;
pub use repository_snapshot::RepositorySnapshotService;
mod turn_checkpoint_service;
pub use turn_checkpoint_service::TurnCheckpointService;
mod task_verification_service;
pub use task_verification_service::TaskVerificationService;
pub mod agent_transcript;
pub mod bot_mesh;
pub mod bot_service;
pub use bot_mesh::BotMeshService;
pub use bot_service::{Bot, BotService, BotSummary};
pub mod account_dirs;
pub mod boundary_events;
pub mod chat_handoff;
pub mod claude_account_migration;
pub(crate) mod claude_rate_limits;
pub mod claude_session_service;
pub mod codex_app_server;
pub mod codex_desktop;
pub mod codex_session_service;
mod ctl_sidecar;
pub mod sidecar_resource;
/// 实现在会话宿主 crate 里（`cc_session_host::output_cursor`），路径保持不变。
pub use cc_session_host::output_cursor as terminal_output_cursor;
// ACP 聊天会话与 PTY 终端共用同一条 CC_PANES_CTL 注入链（src-tauri 侧也要用）。
pub use ctl_sidecar::{session_ctl_env_value, SESSION_CTL_ENV_KEY};
pub mod automation_engine;
pub mod automation_service;
pub mod builtin_skill_sets;
mod cc_switch_import;
#[cfg(test)]
mod cli_descriptor_parity_tests;
pub mod cli_sessions;
pub mod cli_update_service;
mod cursor_bridge_hub;
pub mod cursor_bridge_prompts;
pub mod cursor_bridge_service;
pub mod cursor_session_service;
mod daemon_client;
pub mod default_skill_service;
pub mod device_client;
pub mod device_deploy;
pub mod device_service;
pub mod device_token_service;
mod disk_cleanup_service;
pub mod remote_workspace;
pub use disk_cleanup_service::DiskCleanupService;
pub mod dsh_service;
pub mod environment_check;
pub mod external_provider_import;
mod external_skill_registry;
pub mod external_usage_session_service;
mod filesystem_service;
pub mod freehand_session_service;
mod git_service;
pub mod github_cli;
pub mod heavy_command_normalize;
pub mod heavy_job_environment;
pub mod heavy_job_gate;
mod heavy_job_policy_queue;
pub mod heavy_job_runtime;
pub mod heavy_job_wire;
mod history_service;
mod history_watch_manager;
pub mod host_stdio_mcp;
pub mod hosted_work;
mod journal_service;
pub mod json_schema_lite;
pub mod keep_awake;
mod launch_history_service;
mod launch_profile_service;
pub mod launch_trust_service;
mod layout_snapshot_service;
pub mod library_skill_sets;
pub mod live_resume_session;
pub mod login_account;
pub mod magpie_live;
pub mod mcp_config_service;
pub mod mcp_hub;
mod memory_service;
pub mod mesh_proof;
pub mod native_config;
pub mod opencode_session_service;
pub mod orchestration_lease_service;
pub mod orchestration_write;
pub mod pi_rpc_service;
pub(crate) mod pi_session_service;
pub mod pipe_event_service;
pub mod plan_archive_service;
pub mod plan_service;
pub mod plugin_legacy_drama;
pub mod plugin_legacy_wallpaper;
pub mod plugin_service;
pub mod port_preview_service;
mod port_scanner;
mod process_monitor_service;
mod project_cli_hooks_service;
mod project_context_service;
mod project_service;
mod project_skill_service;
pub mod provider_export_service;
mod provider_resolver;
mod provider_secret_service;
mod provider_service;
mod quick_command_service;
mod rate_limit_snapshot;
pub mod redact_gateway;
pub mod relay_gateway_probe;
pub mod remote_terminal;
pub mod resume_identity;
mod runner_service;
mod session_cost;
#[cfg(test)]
mod session_index_contract_tests;
mod session_index_parser;
pub mod session_index_roots;
mod session_index_service;
pub mod session_launch;
pub mod session_provenance_persist;
pub mod session_relocation;
mod session_restore_service;
pub mod session_state_machine;
mod settings_service;
mod shared_mcp_leftover;
pub mod shared_mcp_owner;
mod shared_mcp_service;
pub mod skill_library_service;
pub mod skill_repo_fetcher;
pub mod skill_service;
mod spec_service;
mod ssh_connection_service;
mod ssh_credential_service;
mod ssh_file_service;
mod ssh_handshake;
pub mod ssh_machine_probe;
mod ssh_machine_service;
pub mod ssh_port_forward;
mod ssh_proxy_bridge;
mod ssh_relay;
mod ssh_terminal_service;
mod system_stats_service;
mod task_binding_service;
mod task_dispatch_service;
mod task_queue_dispatcher;
mod task_queue_service;
pub mod task_queue_worker;
mod terminal_backend;
/// 实现在会话宿主 crate 里（`cc_session_host::output_flow`），路径保持不变。
pub use cc_session_host::output_flow as terminal_output_flow;
mod tab_schedule_service;
mod terminal_path_link_service;
pub mod terminal_service;
mod todo_service;
pub mod transfer_service;
mod uninstall_cleanup_service;
pub mod usage_activity;
pub mod usage_stats_service;
mod user_skill_service;
mod wallpaper_service;
pub mod workbench;
pub mod workflow_driver;
pub mod workflow_engine;
mod workflow_service;
mod workspace_health;
mod workspace_projects_manifest;
mod workspace_service;
mod workspace_skill_service;
mod worktree_service;
pub mod worktree_setup;
// 模块内部自带平台门控：Windows 编译完整实现（inner mod），非 Windows 只暴露
// is_wsl_vm_running 恒 false stub —— 这里不能再整体 cfg 掉，否则非 Windows
// 调用方（usage_stats_service::wsl_scan_allowed）编译失败。
pub mod wsl_cgroup_stats;
pub mod wsl_discovery_service;

pub use agent_transcript::{export_agent_transcript, read_agent_transcript};
pub use cc_switch_import::{CcSwitchImportReport, ImportedProfileHints};
pub use cursor_bridge_hub::CursorBridgeHub;
pub use cursor_bridge_prompts::{
    build_context_prompt, build_do_prompt, normalize_cce_search_result, CCE_RESULT_MARKER,
};
pub use cursor_bridge_service::{CursorBridgeCreateSpec, CursorBridgeService};
pub use daemon_client::{
    app_instance_id, ClaimOutcome, DaemonOrchestratorStatus, TerminalDaemonClient,
    TerminalDaemonManifest, TerminalDaemonStatus, DAEMON_CAPABILITY_ORCHESTRATOR_HOST,
    FORCE_CLAIM_UNSUPPORTED, ORCHESTRATOR_SNAPSHOT_PATH,
};
pub use default_skill_service::{
    BundledSkillInfo, DefaultSkillCleanupReport, DefaultSkillService, SkillGateContext,
    LEGACY_CLEANUP_REPORT_FILE_NAME, MANAGED_SKILLS_SUBDIR,
};
pub use device_client::DeviceDirectory;
pub use device_service::{
    DeviceService, DeviceTokenStore, KeyringDeviceTokenStore, MemoryDeviceTokenStore,
};
pub use device_token_service::{
    DeviceAccessEntry, DeviceTokenRecord, DeviceTokenService, PairingOutcome, PairingRejection,
    DEFAULT_DEVICE_TOKEN_TTL_DAYS,
};
pub use dsh_service::DshService;
pub use external_provider_import::{
    ExternalProviderCandidateView, ExternalProviderPreview, ExternalProviderSource,
};
pub use external_skill_registry::{
    parse_skill_metadata, skill_frontmatter_field, ExternalSkillRegistry,
};
pub use filesystem_service::{ContentSearchLimits, FileSystemService};
pub use git_service::GitService;
pub use github_cli::GithubCliService;
pub use history_service::HistoryService;
pub use history_watch_manager::{HistoryWatchManager, HistoryWatchStats};
pub use journal_service::{JournalIndex, JournalService, SessionSummary};
pub use launch_history_service::{CreatedLaunchHistory, LaunchHistoryService};
pub use launch_profile_service::LaunchProfileService;
pub use layout_snapshot_service::LayoutSnapshotService;
pub use login_account::{
    CreateLoginAccountRequest, DeleteAccountOutcome, LoginAccountRoot, LoginAccountService,
    LoginAccountStatus, LoginAccountView, LoginCommand, LoginState,
};
pub use magpie_live::{MagpieCatalog, MagpieLiveService, MagpieQuotaReport, MagpieRouteStatus};
pub use mcp_config_service::{
    effective_servers_to_json, EffectiveMcpServer, McpConfigService, McpLayer, McpLayerKind,
    McpServerConfig,
};
pub use mcp_hub::McpHubService;
pub use memory_service::MemoryService;
pub use orchestration_lease_service::{
    LeaseAcquiredHook, LeaseClock, LeaseHeartbeat, LeaseService, LeaseTick, TermHeartbeat,
};
pub use pi_rpc_service::{
    PiRpcCommandResponse, PiRpcEvent, PiRpcLaunchSpec, PiRpcService, PiRpcSessionPhase,
    PiRpcSessionSnapshot,
};
pub use pipe_event_service::{PipeEventRequest, PipeEventService};
pub use plan_archive_service::PlanArchiveService;
pub use plan_service::PlanService;
pub use plugin_service::PluginService;
pub use port_preview_service::{PortPreviewService, PortPreviewTunnel};
pub use port_scanner::{ListeningSocket, PortScanner};
pub use process_monitor_service::ProcessMonitorService;
pub use project_cli_hooks_service::{ProjectCliHookGroupStatus, ProjectCliHooksService};
pub use project_context_service::ProjectContextService;
pub use project_service::ProjectService;
pub use project_skill_service::{
    ProjectSkill, ProjectSkillContent, ProjectSkillRoot, ProjectSkillService, WorkspaceProjectSkill,
};
pub use provider_export_service::{
    ExportCandidate, ExportPayload, ExportRejection, ExportStatus, ExportTicket,
    ProviderExportService,
};
pub use provider_resolver::{
    adapt_plan_for_runtime, managed_provider_conflict_env_keys, resolve_provider_plan,
    validate_provider_runtime, ProviderMode, ProviderResolutionInput, ProviderSource,
    ResolvedProviderPlan,
};
pub use provider_secret_service::{
    account_env_secret_key, account_secret_key, provider_env_secret_key, ProviderSecretBackend,
    ProviderSecretStore,
};
pub use provider_service::{
    LaunchEnvOptions, ProviderApiCredentials, ProviderEnvLayer, ProviderEnvPreviewEntry,
    ProviderLaunchEnv, ProviderService, ResolvedEnvVar, MASKED_SECRET,
};
pub use quick_command_service::QuickCommandService;
pub use resume_identity::{should_replace_source, should_retain_incoming, source_priority};
pub use runner_service::RunnerService;
pub use session_index_service::SessionIndexService;
pub use session_provenance_persist::{
    backfill_missing_provenance, cleanup_failed_session_persistence,
    persist_created_session_observation, persist_created_session_or_cleanup,
    ProvenanceBackfillReport,
};
pub use session_restore_service::{
    write_session_checkpoint, write_session_output, SessionRestoreService,
};
pub use session_state_machine::{SessionStateMachine, StateTransition, TransitionListener};
pub use settings_service::{LoginItem, SettingsService};
pub use shared_mcp_service::{AgentMcpServer, SharedMcpService};
pub use skill_library_service::SkillLibraryService;
pub use skill_service::SkillService;
pub use spec_service::SpecService;
pub use ssh_connection_service::SshConnectionService;
pub use ssh_credential_service::SshCredentialService;
pub use ssh_file_service::SshFileService;
pub use ssh_machine_probe::RemoteCcPanes;
pub use ssh_machine_service::{SshConnectivityResult, SshMachineService};
pub use system_stats_service::{DiagnosticProcess, ResourceTreeOptions, SystemStatsService};
pub use tab_schedule_service::TabScheduleService;
pub use task_binding_service::{
    LiveSessionState, TaskBindingService, TerminalObserver, TurnOutcome,
    TOP_LEVEL_RECONCILE_GRACE_SECS,
};
pub use task_dispatch_service::{
    dispatch_permission_yolo_mode, resolve_dispatch_cwd, TaskDispatchService,
};
pub use task_queue_dispatcher::{
    BackendTaskQueueDispatchGateway, TaskQueueDispatchGateway, TaskQueueDispatchOutcome,
    TaskQueueDispatcher, TaskQueueReadiness, TaskQueueSubmitFailure,
};
pub use task_queue_service::{
    TaskQueueService, UnattendedPermissionDecision, TASK_QUEUE_IMAGE_MAX_BYTES,
    TASK_QUEUE_IMAGE_RETENTION, TASK_QUEUE_IMAGE_STORAGE_MAX_BYTES,
};
pub use terminal_backend::{
    set_claim_lost_hook, AutomaticWriteAuthority, CreateSessionOutcome, DaemonTerminalBackend,
    InProcessTerminalBackend, KillConfirmation, SessionPublisher, TerminalAdoptionSnapshot,
    TerminalBackend,
};
pub use terminal_path_link_service::{
    resolve_terminal_path_link, resolve_terminal_path_link_for_desktop, ResolvedTerminalPathLink,
    TerminalLinkContext, TerminalPathKind,
};
pub use terminal_service::{codex_config_overrides_to_json, AgentChatLaunchOverlay};
pub use terminal_service::{
    codex_rollout_exists, codex_rollout_exists_in, HeavyQueueStatus, KillReason, OrchestratorInfo,
    SessionStatusInfo, ShellInfo, TerminalService,
};
pub use todo_service::TodoService;
pub use transfer_service::{CreateToPhone, TransferError, TransferService};
pub use uninstall_cleanup_service::{UninstallCleanupReport, UninstallCleanupService};
pub use usage_stats_service::UsageStatsService;
pub use user_skill_service::{
    InstalledUserSkill, UserSkillContent, UserSkillService, USER_SKILL_MARKDOWN_FILE,
    USER_SKILL_METADATA_FILE,
};
pub use wallpaper_service::{WallpaperFileInfo, WallpaperService};
pub use workbench::{
    BindingContext, SessionContext, SessionHistory, StandardWorkbenchEnvironment,
    WorkbenchEnvironment, WorkbenchService,
};
pub use workflow_service::{
    claim_age, claim_recovery, fenced_without_session, in_flight_launch_window,
    is_workflow_recovery_owned, launch_may_be_in_flight, observe_binding,
    record_failed_workflow_child, recovery_metadata_patch, AdvanceOutcome, ClaimAge, ClaimRecovery,
    DispatchJob, FailedChildMark, LeaseStartup, RecoveryMode, RecoveryReason, RecoveryReport,
    WorkflowLease, WorkflowService, CLAIM_CLOCK_SKEW, LAUNCH_FENCE_GRACE, STALE_CLAIM_AGE,
    WORKFLOW_CHILD_MARK_ATTEMPTS, WORKFLOW_TASK_METADATA_KEY,
};
pub use workspace_health::{check_project_paths, classify_path, PathStatusKind, ProjectPathStatus};
pub use workspace_service::{WorkspaceProjectIdentityMigrationReport, WorkspaceService};
pub use workspace_skill_service::{WorkspaceSkillService, WORKSPACE_SKILL_ROOT};
pub use worktree_service::{WorktreeInfo, WorktreeService};
pub use worktree_setup::{WorktreeSetupPlan, WorktreeSetupService};

pub mod im_bridge;
mod turn_notify_registry;
pub use turn_notify_registry::{TurnMark, TurnNotifyRegistry};
