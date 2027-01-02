//! CLI Tool Adapter Layer for CC-Panes
//!
//! 提供 Trait + Registry 架构，让新增 CLI 工具只需实现 `CliToolAdapter` trait 并注册即可。
//!
//! ```text
//! 新增一个 CLI 工具 = 新建一个文件实现 trait + 注册一行代码
//! ```

mod session_fork;
pub use session_fork::{
    fork_source, is_valid_fork_session_id, push_claude_session_args, push_codex_session_args,
    resume_claude_by_transcript, supports_session_fork,
};

mod antigravity;
pub mod antigravity_hooks;
pub mod antigravity_mcp;
mod antigravity_model;
mod atomic_file;
mod claude;
pub mod claude_rate_limits;
pub use claude_rate_limits::CLAUDE_STATUSLINE_HOOK_OPTION;
mod claude_trust;
mod codex;
pub mod config_backup;
pub mod context_size;
mod cursor;
pub mod descriptor;
pub mod discovery;
mod freehand;
mod fs_atomic;
mod fx;
mod gemini;
mod grok;
mod hook_turn;
pub use hook_turn::{CompactPhase, HookInfo};
pub mod injection_profile;
mod jcode;
mod kimi;
mod kiro;
pub mod launch_args;
pub mod launch_notices;
mod lifecycle;
pub use lifecycle::{ResidueBase, ResidueKind, ResidueScope, TrustRequest, UninstallResidue};
pub mod mcp_config_lifecycle;
pub mod mcp_file_injection;
mod muse;
mod omp;
mod opencode;
mod opencode_isolation;
mod pi;
pub mod project_mcp;
pub mod project_mcp_dialects;
pub mod project_mcp_files;
mod project_skill_leases;
pub mod project_skills;
pub mod remote_workspace;
mod resume_id;
pub use resume_id::{
    resume_id_strategy_for, resume_needs_local_transcript_for, ResumeIdRuntimes, ResumeIdStrategy,
    SessionScan, SessionStore,
};
pub mod skill_mounts;

pub use antigravity::{
    antigravity_provider_args, AntigravityAdapter, ANTIGRAVITY_API_KEY_SETTINGS,
    ANTIGRAVITY_EXECUTABLE, ANTIGRAVITY_GEMINI_DIR_FLAG, ANTIGRAVITY_INITIAL_PROMPT_FLAG,
    ANTIGRAVITY_LAUNCH_CWD_ENV, ANTIGRAVITY_RESUME_FLAG, ANTIGRAVITY_SETTINGS_FLAG,
    ANTIGRAVITY_YOLO_FLAG,
};
pub use antigravity_model::{
    antigravity_effort_for_model, antigravity_model_selection, AntigravityModelSelection,
    LaunchOptionWarning,
};
pub use claude::{ClaudeAdapter, CLAUDE_ACP_PACKAGE};
pub use codex::CodexAdapter;
pub use cursor::CursorAdapter;
pub use descriptor::{descriptor_for, descriptor_for_executable, CliDescriptor};
pub use freehand::{
    freehand_home, freehand_prompt_arg, FreehandAdapter, FREEHAND_EXECUTABLE, FREEHAND_HOME_ENV,
};
pub use fx::FxAdapter;
pub use gemini::GeminiAdapter;
pub use grok::GrokAdapter;
pub use injection_profile::{
    InjectionProfile, InjectionRuntimes, McpChannel, McpInjection, McpIsolation, McpTransport,
    NativeSkillSource, RuntimeInjection, RuntimeSupport, SkillMount, SkillsInjection,
};
pub use jcode::JcodeAdapter;
pub use kimi::KimiAdapter;
pub use kiro::KiroAdapter;
pub use muse::MuseAdapter;
pub use omp::OmpAdapter;
pub use opencode::OpenCodeAdapter;
pub use pi::{
    cleanup_omp_managed_state, cleanup_pi_family_managed_state, cleanup_pi_managed_state,
    pi_managed_custom_base_url, pi_managed_sessions_dir, pi_managed_state_dir,
    pi_managed_state_key, PiAdapter, PiAdapterOptions, PiProjectTrust, PiTransport,
    OMP_AGENT_HOME_DIR, OMP_MANAGED_STATE_DIR_NAME, PI_AGENT_HOME_DIR, PI_CODING_AGENT_DIR_ENV,
    PI_CODING_AGENT_SESSION_DIR_ENV, PI_MANAGED_STATE_DIR_NAME,
};

mod adapter;
mod adapter_types;
mod context;
mod core_mcp_tools;
mod events;
mod executable;
pub mod git_bash;
mod hook_command;
mod launch_options;
mod link_target;
mod npm_shim;
mod process;
mod redact;
mod registry;

pub use adapter::{CliToolAdapter, SkillDeliveryMode};
pub use adapter_types::{
    CliCommandResult, CliProvider, CliToolCapabilities, CliToolInfo, PermissionRequestCapability,
    PermissionRequestValidationError, ProjectHookDefinition, ProjectHookStatus, RemoteMcpSpec,
    StructuredPermissionRequest, TerminalStateProtocol,
};
pub use context::CliAdapterContext;
pub use core_mcp_tools::{
    ccpanes_enabled_tools_override, CCPANES_TOOLS_AUTO_APPROVE_OVERRIDE, CORE_MCP_TOOLS,
};
pub use events::{CcPaneEvent, NativeHookBinding, ToolKind, ToolMatcher};
pub use executable::{
    compare_version_dir_names, extra_unix_tool_dirs, normalize_cli_command, nvm_node_bin_dirs,
    resolve_executable, resolve_login_shell,
};
pub(crate) use hook_command::is_current_hook_command;
pub use hook_command::{build_guarded_hook_command, HookCommandShell};
pub(crate) use launch_options::mcp_proxy_invocation;
pub use launch_options::{
    claude_max_thinking_tokens, codex_reasoning_effort, effort_from_options,
    extra_args_from_options, max_turns_from_options, mcp_proxy_invocation_from_options,
    native_codex_config_args, verbose_from_options, McpProxyInvocation, CODEX_LIGHTWEIGHT_OPTION,
    CODEX_LOW_SPEC_OPTION, HOOK_BINARY_OPTION, LAUNCH_CWD_OPTION,
    MANAGED_PROVIDER_CUSTOM_ENV_OPTION, MANAGED_PROVIDER_ENV_OPTION, MODEL_ID_OPTION,
    NATIVE_CLAUDE_SETTINGS_OPTION, NATIVE_CODEX_CONFIG_OPTION, PROJECT_HOOKS_SYNC_OPTION,
    REGISTERED_ROOTS_OPTION, RESUME_TRANSCRIPT_HINT_OPTION, SESSION_HOME_OPTION,
};
pub use link_target::resolve_link_target;
pub use npm_shim::rewrite_windows_npm_shim;
#[cfg(windows)]
pub use process::run_wsl_script_via_stdin;
pub use process::{no_window_command, run_with_timeout, run_with_timeout_env};
pub use redact::{mask_token_values, redact_args_for_log, redact_cli_text_for_log};
pub use registry::{builtin_registry, CliToolRegistry};

#[cfg(test)]
#[path = "lib_tests_support_tests.rs"]
pub(crate) mod tests_support;
