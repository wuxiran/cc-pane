//! DeepSeek Harness（dsh）托管实例模型
//!
//! dsh 是 DeepSeek 官方的 agent harness，形态是 **profile 启动器**而非 TUI：
//! 随包的 profile 有 `web`（浏览器 UI）、`acp`（ACP stdio）、`headless`（一次性任务）
//! 与 `sdk`/`sdk-minimal`（JSON-RPC stdio），没有可在 PTY 里渲染的界面。因此它不是
//! 一个 `CliTool` 变体，而是两条独立形态：「CC-Panes 托管的本地 Web 服务 + 浏览器
//! 窗格」（`web`），以及 Agent Chat 的 ACP 引擎（`acp`，见 `dsh_service::acp`）。
//!
//! 注入面全部走 `--patch` overlay（优先级最高，可插入新行）、进程环境与 ACP 的
//! `mcpServers`，**不改 dsh 一行代码**。CC-Panes 用自己的托管 home
//! （`<data>/dsh-home`），用户的 `~/.dsh` 只在用户同意关联后经 `dsh_service::sync`
//! 双向同步，注入材料永远不进入任何一个 home。

use serde::{Deserialize, Serialize};

/// 一个托管中的 dsh web 实例。
///
/// **整个托管 home 只有一个**，所有 dsh 标签共享它。粒度由两条约束夹出：
///
/// - 一个 home 只能有一个 web 进程：dsh 的持久化走 `storage-json`，语义是
///   「内存态权威 + 每次写重发整个文件」，单写者模型且无跨进程锁。两个进程
///   共享一个 `$DSH_HOME` 能同时启动、零报错，但后写者会把前者的工作区登记
///   整份覆盖——静默丢数据。
/// - home 只该有一个：API key（`.credentials.yaml`）、插件（`profiles/*`）与会话
///   历史都在 home 下。按工作空间分 home 时，一个工作空间装的插件、填的 key
///   在别的工作空间与 Agent Chat 里都看不见。
///
/// 工作空间之间的区分交给 dsh 自己的工作区列表（CC-Panes 把全部项目推过去）。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DshInstance {
    /// 实例键。现在恒为 `shared`（一个 home 一个 web 实例）；字段保留是因为
    /// orchestrator 的 `dsh:<key>:<session>` 寻址格式依赖它。
    pub workspace_key: String,
    /// 实际监听端口（`--port 0` 由 OS 分配后从 stdout 回读）
    pub port: u16,
    /// 子进程 pid
    pub pid: u32,
    /// 该实例的 `$DSH_HOME`（托管 home）
    pub dsh_home: String,
    /// 浏览器窗格要导航的地址：启动行打印的**完整** URL。0.2.x 起带一次性
    /// 进程 token（`/?token=…`），浏览器凭它换会话 cookie；loopback RPC 也用它
    /// 做同样的交换（见 `dsh_workspace_sync`）。
    pub url: String,
}

/// 启动一个实例所需的注入材料。
///
/// 注入共用一个 `--patch` 文件，由 `DshService` 在启动前生成到
/// `<data>/dsh-overlay/`——不在任何 dsh home 里。
#[derive(Debug, Clone, Default)]
pub struct DshLaunchSpec {
    /// ccpanes MCP 端点（含本次 launchId 与 token）。None 则不注入 MCP。
    pub mcp_url: Option<String>,
    /// skill 目录（走 `customSkillDirs`，rank 300）。空则不注入。
    pub skill_dirs: Vec<String>,
    /// Claude Code 形态的 hooks.json 路径（经 `dsh-hooks-claude-code` 桥）。
    pub hooks_config_path: Option<String>,
    /// 项目目录，同时作为 hook 的 `${CLAUDE_PROJECT_DIR}` 与会话工作目录。
    pub project_dir: Option<String>,
    /// 工作空间路径。web 实例已不按它分（见 `DshInstance`）；ACP 用它挑
    /// 工作空间级 skill 目录与 overlay 文件名。
    pub workspace_path: Option<String>,
    /// 注入给子进程的环境变量（API key 等）。
    ///
    /// 凭据**只从这里走**，不写 `$DSH_HOME/.credentials.yaml`。dsh 的解析顺序是
    /// `.credentials.yaml` > 进程环境 > `.env`：用户自己存的 key 天然压过我们；
    /// 用户写在 `.env` 里的同名变量由 `DshService` 启动前剔除，同样让用户的赢。
    pub env: Vec<(String, String)>,
    /// `llm-pi-ai` 的 `providers` 配置。
    ///
    /// 走 patch 层而非 `settings.yaml`：后者是 dsh 自己的可读写状态文件，
    /// 我们整份覆盖会抹掉用户在它 UI 里改的设置。
    pub providers: Option<serde_json::Value>,
    /// `[cliLaunchers.overrides.dsh] command = "..."`：指定 dsh 可执行文件。
    /// Node 仍按 dsh 的 `engines.node` 另行挑选（见 `dsh_service::node_runtime`）。
    pub executable_override: Option<String>,
}

/// 一轮 home 同步的结果（日志只记项名，从不含凭据值）。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DshSyncSummary {
    /// 已关联的用户 home；未关联时为 None（本轮只做了旧数据并入）。
    pub user_home: Option<String>,
    pub changes: Vec<String>,
    /// 两边都改过、按 mtime 新者胜裁决的项。
    pub conflicts: Vec<String>,
    /// 会话租约正被持有、本轮跳过的会话。
    pub skipped_live: Vec<String>,
    pub errors: Vec<String>,
}

/// 前端用：dsh 可用性与用户环境的关联状态。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DshEnvironmentInfo {
    /// dsh 找得到且有满足 `engines.node` 的 Node。
    pub available: bool,
    /// 不可用时的原因。
    pub unavailable_reason: Option<String>,
    /// 探测到的用户 dsh 环境（`$DSH_HOME` 或 `~/.dsh`）。
    pub user_home: Option<String>,
    /// `none` / `linked` / `declined`
    pub link: crate::services::dsh_service::DshLinkDecision,
    /// CC-Panes 托管的 `$DSH_HOME`。
    pub managed_home: String,
}
