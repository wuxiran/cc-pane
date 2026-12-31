//! Codex 的静态知识

use crate::descriptor::{
    AcpDescriptor, AcpProgram, CliDescriptor, EndpointPreference, HomeDescriptor,
    InstallDescriptor, InstallMethod, ProviderEnvDescriptor, WslInstall, ANY_OS, GEMINI_API_BASE,
    MAC,
};

/// 静态知识（docs/124 descriptor 组）。
pub(crate) const DESCRIPTOR: CliDescriptor = CliDescriptor {
    id: "codex",
    display_name: "Codex CLI",
    product_name: "Codex",
    short_name: "Codex",
    executable: "codex",
    always_auto_approves: false,
    home: Some(HomeDescriptor {
        dir_env_var: "CODEX_HOME",
        default_rel_home: ".codex",
        data_subdir: None,
        transcript_subdir: Some("sessions"),
        shared: &[
            "config.toml",
            "AGENTS.md",
            "AGENTS.override.md",
            "skills",
            "prompts",
            "rules",
        ],
        isolated: &[
            "auth.json",
            "sessions",
            "archived_sessions",
            "history.jsonl",
            "session_index.jsonl",
            "memories",
        ],
        isolation_env: None,
    }),
    install: InstallDescriptor {
        homepage: Some("https://github.com/openai/codex"),
        methods: &[
            InstallMethod::new("npm", "npm install -g @openai/codex", ANY_OS, Some("npm")),
            InstallMethod::new("Homebrew", "brew install --cask codex", MAC, Some("brew")),
        ],
        npm_package: Some("@openai/codex"),
        pypi_package: None,
        self_update: None,
        wsl: Some(WslInstall::Npm),
        missing_hint: None,
    },
    provider_env: ProviderEnvDescriptor {
        conflict_vars: &[
            "CODEX_API_KEY",
            "OPENAI_API_KEY",
            "OPENAI_BASE_URL",
            "CCPANES_CODEX_API_KEY",
        ],
        // 没有环境变量，只有 config 的 `analytics.enabled`，由适配器追加 `-c`。
        telemetry_opt_out: &[],
        endpoint: EndpointPreference::CodexWire,
        gemini_base_url_var: GEMINI_API_BASE,
    },
    // 走 ACP 桥；引擎列表里默认的「Codex」是原生 App Server（core 的 `acp_engine`）。
    acp: Some(AcpDescriptor {
        label: "Codex (ACP)",
        program: AcpProgram::Npx("@agentclientprotocol/codex-acp@2.2.2"),
        args: &[],
        requirement: "npm (npx) + logged-in Codex CLI",
        env: &[],
        registry_id: Some("codex-acp"),
        executable_env: None,
    }),
};
