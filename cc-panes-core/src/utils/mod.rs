mod app_paths;
pub mod atomic_file;
pub mod binary_identity;
pub mod claude_path;
pub mod command;
pub mod context_size;
pub mod diagnostic_log;
pub mod disk_follower;
pub mod error;
pub mod error_codes;
pub mod file_lock;
pub mod git_command;
pub mod host_path;
pub mod launch_request;
pub mod local_origin;
pub mod macos_privacy;
pub mod orchestrator_bind;
pub mod orchestrator_manifest;
pub mod orchestrator_manifest_lifecycle;
pub mod path_normalize;
pub mod path_validator;
pub mod perf_env;
pub mod process_alive;
pub mod project_dirs;
pub mod project_identity;
pub mod sqlite_path;
pub mod text_encoding;
pub mod tokio_runtime;

pub use app_paths::{app_config_dir, AppPaths, APP_CONFIG_DIR_ENV, APP_DIR_NAME};
pub use claude_path::{encode_claude_project_path, is_claude_project_match};
pub use command::{no_window_command, no_window_tokio_command};
pub use context_size::{
    apply_context_size_suffix, parse_context_size_tokens, parse_context_window_from_model,
};
pub use error::{AppError, AppResult};
pub use git_command::{
    git_https_credential_env, output_with_stdin, output_with_timeout, output_with_timeout_limit,
    prepare_git_clone_auth, redact_git_url, GIT_CHECKOUT_TIMEOUT, GIT_LOCAL_TIMEOUT,
    GIT_MAX_OUTPUT_BYTES, GIT_NETWORK_TIMEOUT,
};
pub use host_path::{
    classify_launch_cwd_for_host, validate_launch_cwd, validate_spawn_cwd, HostPlatform,
    LaunchRuntime,
};
pub use launch_request::{
    ensure_cli_color_env, ensure_utf8_locale, mint_birth_anchors,
    normalize_session_request_for_current_host, normalize_session_request_for_host, BirthAnchors,
    CLI_COLOR_ENV_FORWARD_KEYS,
};
pub use path_normalize::{
    normalize_project_path, paths_equivalent, simplify_opt_path_str, simplify_path,
    simplify_path_str,
};
pub use path_validator::{
    sanitize_path_display, validate_command, validate_git_url, validate_mcp_name, validate_path,
    validate_relative_path, validate_ssh_info, validate_ssh_machine, validate_worktree_name,
};
pub use perf_env::{
    apply_perf_env, build_perf_env, PerfEnvPlan, PerfEnvRuntime, PERF_ENV_FORWARD_KEYS,
    PERF_ENV_PORTABLE_KEYS, RIPGREP_CONFIG_ENV,
};
pub use project_identity::{
    canonical_project_path, project_identity_key, project_paths_equivalent,
    repair_persisted_project_path,
};
pub use text_encoding::decode_text_lossy_gbk;
pub use tokio_runtime::{tokio_worker_threads, tokio_worker_threads_from_env, TOKIO_WORKERS_ENV};
