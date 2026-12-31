//! Claude Code 的静态知识

use crate::descriptor::{
    AcpDescriptor, AcpProgram, CliDescriptor, EndpointPreference, HomeDescriptor,
    InstallDescriptor, InstallMethod, ProviderEnvDescriptor, WslInstall, ANY_OS, GEMINI_API_BASE,
    MAC, SCRIPT, UNIX, WINDOWS,
};

/// Claude 的 ACP 桥（`npx -y` 的包与 pin 版本）。
pub const CLAUDE_ACP_PACKAGE: &str = "@agentclientprotocol/claude-agent-acp@0.70.0";

/// 静态知识（docs/124 descriptor 组）。
pub(crate) const DESCRIPTOR: CliDescriptor = CliDescriptor {
    id: "claude",
    display_name: "Claude Code",
    product_name: "Claude Code",
    short_name: "Claude",
    executable: "claude",
    always_auto_approves: false,
    // `CLAUDE_CONFIG_DIR` 替换 `~/.claude`。换目录后全局状态文件是 `<目录>/.claude.json`
    // （里面有账号邮箱，也有用户级 MCP——它不共享）。
    home: Some(HomeDescriptor {
        dir_env_var: "CLAUDE_CONFIG_DIR",
        default_rel_home: ".claude",
        data_subdir: None,
        transcript_subdir: Some("projects"),
        shared: &[
            "settings.json",
            "keybindings.json",
            "CLAUDE.md",
            "skills",
            "commands",
            "agents",
            "rules",
            "output-styles",
            "hooks",
            "plugins",
            // 计划文件：不是凭据也不是会话历史，共享后各账号写的 plan 都落在默认目录一处
            // （`settings.json` 里的 `plansDirectory` 本就是共享的）。账号里已有非空 plans 目录时保持不动。
            "plans",
        ],
        isolated: &[
            ".claude.json",
            ".credentials.json",
            "projects",
            "history.jsonl",
            "sessions",
            "todos",
            "shell-snapshots",
            "session-env",
            "file-history",
        ],
        isolation_env: None,
    }),
    install: InstallDescriptor {
        homepage: Some("https://code.claude.com/docs/en/setup"),
        methods: &[
            InstallMethod::new(
                SCRIPT,
                "curl -fsSL https://claude.ai/install.sh | bash",
                UNIX,
                Some("curl"),
            ),
            InstallMethod::new(
                SCRIPT,
                "irm https://claude.ai/install.ps1 | iex",
                WINDOWS,
                None,
            ),
            InstallMethod::new(
                "Homebrew",
                "brew install --cask claude-code",
                MAC,
                Some("brew"),
            ),
            InstallMethod::new(
                "npm",
                "npm install -g @anthropic-ai/claude-code",
                ANY_OS,
                Some("npm"),
            ),
        ],
        npm_package: Some("@anthropic-ai/claude-code"),
        pypi_package: None,
        self_update: Some("claude update"),
        wsl: Some(WslInstall::Npm),
        missing_hint: None,
    },
    provider_env: ProviderEnvDescriptor {
        conflict_vars: &[
            "ANTHROPIC_API_KEY",
            "ANTHROPIC_AUTH_TOKEN",
            "ANTHROPIC_BASE_URL",
            "ANTHROPIC_MODEL",
            "ANTHROPIC_DEFAULT_SONNET_MODEL",
            "ANTHROPIC_DEFAULT_HAIKU_MODEL",
            "ANTHROPIC_DEFAULT_OPUS_MODEL",
            "CLAUDE_CODE_SUBAGENT_MODEL",
            "CLAUDE_CODE_USE_BEDROCK",
            "CLAUDE_CODE_USE_VERTEX",
            "AWS_REGION",
            "AWS_PROFILE",
            "CLOUD_ML_REGION",
            "ANTHROPIC_VERTEX_PROJECT_ID",
            "CLAUDE_CONFIG_DIR",
        ],
        telemetry_opt_out: &[("DISABLE_TELEMETRY", "1"), ("DISABLE_ERROR_REPORTING", "1")],
        endpoint: EndpointPreference::Anthropic,
        gemini_base_url_var: GEMINI_API_BASE,
    },
    acp: Some(AcpDescriptor {
        label: "Claude Code",
        program: AcpProgram::Npx(CLAUDE_ACP_PACKAGE),
        args: &[],
        requirement: "npm (npx) + logged-in Claude Code",
        env: &[],
        registry_id: Some("claude-acp"),
        executable_env: Some("CLAUDE_CODE_EXECUTABLE"),
    }),
};
