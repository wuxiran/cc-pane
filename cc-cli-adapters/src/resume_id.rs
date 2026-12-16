//! 会话 id（resume id）获取策略：每个 CLI 怎样让 CC-Panes 知道「这次启动对应哪个会话」（docs/124 launch 组）。
//!
//! 适配器只声明策略；捕获器与会话索引在 core，按策略启动，不认 CLI。

/// 策略在哪些运行时有效。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResumeIdRuntimes {
    pub local: bool,
    pub wsl: bool,
    pub ssh: bool,
}

impl ResumeIdRuntimes {
    pub const NONE: Self = Self::new(false, false, false);
    pub const LOCAL: Self = Self::new(true, false, false);
    pub const LOCAL_AND_WSL: Self = Self::new(true, true, false);

    const fn new(local: bool, wsl: bool, ssh: bool) -> Self {
        Self { local, wsl, ssh }
    }

    /// `runtime_kind` 取启动记录里的 `local` / `wsl` / `ssh`；未知值一律不支持。
    pub fn supports(self, runtime_kind: &str) -> bool {
        match runtime_kind {
            "local" => self.local,
            "wsl" => self.wsl,
            "ssh" => self.ssh,
            _ => false,
        }
    }
}

/// 可按「启动目录 + 启动时间」反查新会话的落盘格式。读取器在 core。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionStore {
    /// `$CODEX_HOME/sessions/**/rollout-*.jsonl`
    CodexRollouts,
    /// `~/.cursor/chats/**/meta.json`
    CursorChats,
    /// `$FREEHAND_HOME/sessions/*/session.json`
    FreehandSessions,
}

impl SessionStore {
    pub const ALL: [Self; 3] = [
        Self::CodexRollouts,
        Self::CursorChats,
        Self::FreehandSessions,
    ];

    /// 落库的 `resume_source`；可信度排序见 core 的 `resume_identity::source_priority`。
    pub const fn source(self) -> &'static str {
        match self {
            Self::CodexRollouts => "rollout-scan",
            Self::CursorChats => "cursor-chat-scan",
            Self::FreehandSessions => "freehand-session-scan",
        }
    }
}

/// 启动后在后台扫描会话目录。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionScan {
    pub store: SessionStore,
    pub runtimes: ResumeIdRuntimes,
}

/// 会话 id 的**主要**获取方式。恢复已有会话时 id 已知，各策略都不再捕获。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResumeIdStrategy {
    /// CC-Panes 启动前预发号，经启动参数传给 CLI。
    Issued,
    /// CLI 把会话 id 写进终端标题（OSC 0/2）；标题链路失灵时扫描会话目录兜底。
    TerminalTitle { fallback: SessionScan },
    /// 没有任何自报通道，只能扫描会话目录。
    DirectoryScan(SessionScan),
    /// CLI 的 SessionStart hook 上报会话 id。
    HookReport { runtimes: ResumeIdRuntimes },
    /// 不在启动时捕获；会话索引扫描时按目录 + 时间与启动记录对账。
    SessionIndex { runtimes: ResumeIdRuntimes },
    /// 拿不到：历史里不会有可恢复的 id。
    Unsupported,
}

impl ResumeIdStrategy {
    pub const fn is_issued(self) -> bool {
        matches!(self, Self::Issued)
    }

    /// 能拿到 id 的运行时。
    ///
    /// 预发号与标题依赖启动参数，远端 SSH 命令目前不带这些参数，所以 SSH 不在内；
    /// 终端服务据此决定要不要发号。
    pub const fn runtimes(self) -> ResumeIdRuntimes {
        match self {
            Self::Issued => ResumeIdRuntimes::LOCAL_AND_WSL,
            Self::TerminalTitle { fallback } => fallback.runtimes,
            Self::DirectoryScan(scan) => scan.runtimes,
            Self::HookReport { runtimes } | Self::SessionIndex { runtimes } => runtimes,
            Self::Unsupported => ResumeIdRuntimes::NONE,
        }
    }

    /// 标题捕获的兜底扫描；其他策略没有。
    pub const fn title_fallback(self) -> Option<SessionScan> {
        match self {
            Self::TerminalTitle { fallback } => Some(fallback),
            _ => None,
        }
    }

    /// 会话 id 的 UUID 版本，只用来提示「id 可能绑错了 CLI」。没核实过的返回 `None`。
    ///
    /// 预发号由 CC-Panes 用 `Uuid::new_v4` 生成；Codex 的 thread-id 是 v7（docs/45 实证）。
    pub const fn expected_uuid_version(self) -> Option<usize> {
        match self {
            Self::Issued => Some(4),
            Self::TerminalTitle { fallback } => match fallback.store {
                SessionStore::CodexRollouts => Some(7),
                SessionStore::CursorChats | SessionStore::FreehandSessions => None,
            },
            _ => None,
        }
    }
}

/// 按 CLI id 查内置适配器声明的策略；未注册的 id 为 [`ResumeIdStrategy::Unsupported`]。
pub fn resume_id_strategy_for(cli_id: &str) -> ResumeIdStrategy {
    crate::builtin_registry()
        .get(cli_id)
        .map_or(ResumeIdStrategy::Unsupported, |adapter| {
            adapter.resume_id_strategy()
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_builtin_cli_declares_its_strategy() {
        let scan = |store, runtimes| SessionScan { store, runtimes };
        let expected = [
            ("claude", ResumeIdStrategy::Issued),
            ("grok", ResumeIdStrategy::Issued),
            (
                "codex",
                ResumeIdStrategy::TerminalTitle {
                    fallback: scan(SessionStore::CodexRollouts, ResumeIdRuntimes::LOCAL_AND_WSL),
                },
            ),
            (
                "cursor",
                ResumeIdStrategy::DirectoryScan(scan(
                    SessionStore::CursorChats,
                    ResumeIdRuntimes::LOCAL_AND_WSL,
                )),
            ),
            (
                "freehand",
                ResumeIdStrategy::DirectoryScan(scan(
                    SessionStore::FreehandSessions,
                    ResumeIdRuntimes::LOCAL,
                )),
            ),
            (
                "antigravity",
                ResumeIdStrategy::HookReport {
                    runtimes: ResumeIdRuntimes::LOCAL,
                },
            ),
            (
                "pi",
                ResumeIdStrategy::SessionIndex {
                    runtimes: ResumeIdRuntimes::LOCAL_AND_WSL,
                },
            ),
            (
                "omp",
                ResumeIdStrategy::SessionIndex {
                    runtimes: ResumeIdRuntimes::LOCAL_AND_WSL,
                },
            ),
            ("opencode", ResumeIdStrategy::Unsupported),
            ("gemini", ResumeIdStrategy::Unsupported),
            ("kimi", ResumeIdStrategy::Unsupported),
            ("jcode", ResumeIdStrategy::Unsupported),
            ("kiro", ResumeIdStrategy::Unsupported),
            ("fx", ResumeIdStrategy::Unsupported),
            ("muse", ResumeIdStrategy::Unsupported),
        ];
        assert_eq!(
            expected.len(),
            crate::builtin_registry().list_tools().len(),
            "新增 CLI 必须在这里写明策略"
        );
        for (cli, strategy) in expected {
            assert_eq!(resume_id_strategy_for(cli), strategy, "{cli}");
        }
        assert_eq!(
            resume_id_strategy_for("not-a-cli"),
            ResumeIdStrategy::Unsupported
        );
    }

    /// `supports_issued_session_id` 与策略必须说同一件事：默认实现由前者推导，覆盖时不得矛盾。
    #[test]
    fn issued_strategy_matches_the_capability_flag() {
        for (cli, capabilities) in crate::builtin_registry().list_capabilities() {
            let strategy = resume_id_strategy_for(&cli);
            assert_eq!(
                strategy.is_issued(),
                capabilities.supports_issued_session_id,
                "{cli}"
            );
            if strategy != ResumeIdStrategy::Unsupported {
                assert!(
                    capabilities.supports_resume,
                    "{cli} captures an id it cannot resume"
                );
            }
        }
    }

    #[test]
    fn unknown_runtime_is_never_supported() {
        assert!(ResumeIdRuntimes::LOCAL_AND_WSL.supports("wsl"));
        assert!(!ResumeIdRuntimes::LOCAL_AND_WSL.supports("ssh"));
        assert!(!ResumeIdRuntimes::LOCAL_AND_WSL.supports("container"));
    }
}
