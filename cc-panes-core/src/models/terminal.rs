use std::collections::{BTreeMap, HashMap};

use serde::{Deserialize, Serialize};

use crate::models::launch_profile::LaunchProviderSelection;

/// 由**同一份清单**生成 `CliTool` 枚举、`as_id`、`from_id` 与 `ALL`。
///
/// 手写这四处时，新增变体漏掉其中任何一处都不会编译失败——`ALL` 尤其危险，
/// 它漏项不会有任何信号，而下游穷举守卫（前端四张表的覆盖测试）正是靠它取全集，
/// 于是「守卫本身漏掉新 CLI」而看不出来。清单化之后这四者不可能不同步。
macro_rules! define_cli_tools {
    ($( $(#[$meta:meta])* $variant:ident => $id:literal ),+ $(,)?) => {
        /// CLI 工具类型
        ///
        /// `Deserialize` 为手写实现（见下方 `impl Deserialize for CliTool`）：
        /// 历史数据里可能存着已移除的 CLI id（如 "glm"），反序列化时回退到
        /// 默认值 `None`，而不是让整条记录加载失败。
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Default)]
        #[serde(rename_all = "snake_case")]
        pub enum CliTool {
            $( $(#[$meta])* $variant, )+
        }

        impl CliTool {
            /// 转换为 CLI 适配器注册表中的 id 字符串
            pub fn as_id(&self) -> &str {
                match self {
                    $( CliTool::$variant => $id, )+
                }
            }

            /// `as_id` 的逆：从适配器注册表 id 解析回枚举。
            ///
            /// 这是**唯一**的正向解析入口。此前 `preview_cli_tool`
            /// （launch_profile_service）与 `parse_launch_cli_tool`
            /// （orchestrator_service）各抄了一份。调用方各自保留自己的错误语义与
            /// 准入白名单，但字符串到枚举的映射只在这里定义。
            pub fn from_id(id: &str) -> Option<Self> {
                Some(match id {
                    $( $id => CliTool::$variant, )+
                    _ => return None,
                })
            }

            /// 全部变体，供穷举遍历使用（与枚举同源生成，不可能漏项）。
            pub const ALL: &'static [CliTool] = &[ $( CliTool::$variant, )+ ];
        }
    };
}

define_cli_tools! {
    #[default]
    None => "none",
    Claude => "claude",
    Codex => "codex",
    Gemini => "gemini",
    Kimi => "kimi",
    Opencode => "opencode",
    Cursor => "cursor",
    Grok => "grok",
    Pi => "pi",
    Omp => "omp",
    Jcode => "jcode",
    Antigravity => "antigravity",
    Kiro => "kiro",
    Fx => "fx",
    Muse => "muse",
    Freehand => "freehand",
}

impl<'de> Deserialize<'de> for CliTool {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let id = String::deserialize(deserializer)?;
        Ok(CliTool::from_id(&id).unwrap_or(CliTool::None))
    }
}

/// 实时启动请求专用的**严格** `cli_tool` 反序列化。
///
/// `CliTool` 自身的 `Deserialize` 对未知 id 宽松回退到 `None`，这是给持久化数据
/// （启动历史、保存的布局、设置）用的。但启动请求里 `None` + `launch_claude=true`
/// 会被 `effective_cli_tool` 解释成 Claude——于是一个不认识新 CLI（如 kiro / fx）
/// 的旧 daemon / 旧 app 会把它静默启动成 Claude。实时请求里未知 id 必须报错。
///
/// 仍然接受：缺字段（由 `#[serde(default)]` 处理）、`null`、空串、`"none"`
/// ——都视为 `CliTool::None`，保持老客户端只发 `launchClaude` 的兼容行为。
pub fn deserialize_live_cli_tool<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<CliTool, D::Error> {
    match Option::<String>::deserialize(deserializer)?.as_deref() {
        None | Some("") => Ok(CliTool::None),
        Some(id) => CliTool::from_id(id).ok_or_else(|| {
            serde::de::Error::custom(format!(
                "unknown CLI tool '{id}' - this daemon/app version may be older than the UI; \
                 update or restart cc-panes (and its daemon) before launching it"
            ))
        }),
    }
}

#[cfg(test)]
#[path = "terminal_cli_tool_id_tests.rs"]
mod cli_tool_id_tests;

#[cfg(test)]
#[path = "terminal_live_cli_tool_tests.rs"]
mod live_cli_tool_tests;

#[cfg(test)]
#[path = "terminal_extra_mcp_tests.rs"]
mod extra_mcp_tests;

/// WSL 启动信息
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WslLaunchInfo {
    pub remote_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_remote_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub distro: Option<String>,
}

/// 调用方为这一次启动额外加的 HTTP MCP server（如远程设备回连本机 orchestrator 的
/// `ccpanes-mac`）。只作用于这一次启动：不进启动历史 / 会话快照，只写进 CLI 需要的
/// 每会话 MCP 配置。校验见 `terminal_service::extra_mcp`。
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtraMcpServer {
    pub name: String,
    pub url: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub headers: BTreeMap<String, String>,
}

/// 手写 Debug：请求头的值常带 token，URL 的 query 也可能带，一律不打出来。
impl std::fmt::Debug for ExtraMcpServer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ExtraMcpServer")
            .field("name", &self.name)
            .field("url", &redact_url_query(&self.url))
            .field("header_names", &self.headers.keys().collect::<Vec<_>>())
            .finish()
    }
}

/// 去掉 URL 的 query / fragment（日志与 Debug 用）。
pub fn redact_url_query(url: &str) -> String {
    match url.find(['?', '#']) {
        Some(index) => format!("{}?<redacted>", &url[..index]),
        None => url.to_string(),
    }
}

/// 创建终端会话请求
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateSessionRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launch_id: Option<String>,
    pub project_path: String,
    /// Independent runtime cwd; None preserves workspace-first launch behavior.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launch_cwd: Option<String>,
    pub cols: u16,
    pub rows: u16,
    pub workspace_name: Option<String>,
    pub provider_id: Option<String>,
    /// 供应商下的账号；不指定时用供应商的默认账号。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_account_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_id: Option<String>,
    #[serde(default)]
    pub provider_selection: LaunchProviderSelection,
    pub launch_profile_id: Option<String>,
    pub workspace_path: Option<String>,
    pub workspace_snapshot_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin_layout_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin_tab_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin_terminal_pane_id: Option<String>,
    /// Restore-only compare-and-create token. A claim-capable daemon atomically reuses this
    /// session when it is still live and identity-compatible, otherwise it creates only after
    /// proving the expected session is gone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_saved_session_id: Option<String>,
    #[serde(default)]
    pub launch_claude: bool,
    /// 实时请求严格解析：未知 id 报错而不是回落到 Claude（见 `deserialize_live_cli_tool`）。
    #[serde(default, deserialize_with = "deserialize_live_cli_tool")]
    pub cli_tool: CliTool,
    pub resume_id: Option<String>,
    #[serde(default)]
    pub skip_mcp: bool,
    pub append_system_prompt: Option<String>,
    #[serde(default, alias = "prompt", skip_serializing_if = "Option::is_none")]
    pub initial_prompt: Option<String>,
    /// per-launch YOLO 覆盖：None = 跟随 launch profile 解析值
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub yolo_mode: Option<bool>,
    /// per-launch adapter 选项（约定键：effort/extraArgs/verbose/maxTurns），
    /// 与 profile.adapter_options 合并，request 覆盖同名键
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub adapter_options: Option<HashMap<String, serde_json::Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extra_env: Option<HashMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ssh: Option<crate::models::workspace::SshConnectionInfo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wsl: Option<WslLaunchInfo>,
    /// 调用方附加的 HTTP MCP server（只作用于这一次启动，见 [`ExtraMcpServer`]）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extra_mcp_servers: Vec<ExtraMcpServer>,
}

impl CreateSessionRequest {
    /// 兼容映射：优先使用 cli_tool，fallback 到 launch_claude
    pub fn effective_cli_tool(&self) -> CliTool {
        match self.cli_tool {
            CliTool::None if self.launch_claude => CliTool::Claude,
            other => other,
        }
    }
}

/// 调整终端大小请求
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResizeRequest {
    pub session_id: String,
    pub cols: u16,
    pub rows: u16,
}

/// 终端输出事件
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalOutput {
    pub session_id: String,
    pub data: String,
    /// 本批数据最后一个 raw chunk 的 seq（与 ReplayBuffer 记账同源，M3b-2）。
    /// None = 该路径不产 seq（轮询降级 / 旧 daemon）；旧端收到多字段自然忽略。
    #[serde(default, rename = "endSeq", skip_serializing_if = "Option::is_none")]
    pub end_seq: Option<u64>,
    /// 本批之前 PTY 刚被 resize 成的网格（只在 resize 后的第一批带）。镜像客户端
    /// 据此在写本批前把本地网格换成 PTY 网格；旧端忽略。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub geometry: Option<TerminalGeometry>,
}

/// 单会话的输出投递水位（B-5 诊断）。
///
/// 这几个数是后续调参与线上排障的唯一依据：`in_flight_bytes` 是 Stage 3 暂停闸门
/// 的输入，`ever_acked` 决定闸门是否要对不支持回执的客户端降级放行，
/// `ack_silence_ms` 是 Stage 4 卡死看门狗的判据。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalOutputFlowStat {
    pub session_id: String,
    /// 已 emit 的累计字节（= 最后一批的 endSeq）。
    pub sent_seq: u64,
    /// 前端确认已消化的累计字节。
    pub acked_seq: u64,
    /// 已发出但未确认，即当前背压水位。
    pub in_flight_bytes: u64,
    /// 是否收到过任何回执。false = 对端无回执能力，闸门必须放行。
    pub ever_acked: bool,
    /// 距上次回执的毫秒数；从未收到过时为 None。
    pub ack_silence_ms: Option<u64>,
}

/// 终端重放快照的屏幕模式
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TerminalBufferMode {
    Normal,
    Alternate,
}

/// attach-existing 时用于重建当前屏幕状态的原始 VT 快照
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalReplaySnapshot {
    pub data: String,
    pub buffer_mode: TerminalBufferMode,
}

/// 前端拍摄的终端画面照片（SerializeAddon 产物），以 raw 流字节锚点配对。
///
/// `anchor_seq` = 拍照时前端已确认写入 xterm 的最后一个 raw chunk 的 endSeq；
/// 照片语义 = 「seq ≤ anchor 的全部 raw 字节的渲染效果」。
/// `checkpoint_epoch` 由 ReplayBuffer 创建时生成，daemon 重启 / 会话重建后
/// 必不相同，天然失效旧照片（绝不复用 daemon_generation）。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalCheckpoint {
    pub checkpoint_epoch: u64,
    pub anchor_seq: u64,
    pub snapshot_ansi: String,
    pub buffer_mode: TerminalBufferMode,
    pub cols: u16,
    pub rows: u16,
    pub checkpointed_at_ms: u64,
}

/// checkpoint+delta 结构化恢复响应（裁决 B：photo 直写、delta 必须过
/// renderTerminalData，二者写入管道不同，不能预拼接）。
///
/// `checkpoint_epoch` 随读返回：前端上传照片时必须带同一 epoch。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalRecoverySnapshot {
    #[serde(default)]
    pub checkpoint: Option<TerminalCheckpoint>,
    pub delta: String,
    pub buffer_mode: TerminalBufferMode,
    pub end_seq: u64,
    pub checkpoint_epoch: u64,
    /// delta 起点时的 PTY 尺寸。raw 字节是按这个宽度画的（Ink 的光标上移/擦行
    /// 依赖列宽），重放前必须先把 xterm 调到它，否则残帧堆进 scrollback。
    /// 旧 daemon 不发 → None，前端回落「按当前尺寸写」。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delta_geometry: Option<TerminalGeometry>,
    /// delta 窗口内的 PTY resize，按出现顺序；offset 为 delta 字符串的
    /// UTF-16 码元下标（JS 字符串下标），重放到此处前 resize xterm。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub delta_resizes: Vec<TerminalDeltaResize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalGeometry {
    pub cols: u16,
    pub rows: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalDeltaResize {
    pub offset: u64,
    pub cols: u16,
    pub rows: u16,
}

/// store_checkpoint 的结构化结果（tag 化以便未来跨 REST 传输）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum StoreCheckpointOutcome {
    #[serde(rename_all = "camelCase")]
    Accepted { anchor_seq: u64 },
    /// epoch 不等：照片来自旧的 buffer 世代（daemon 重启 / 会话重建）。
    RejectedEpochMismatch,
    /// anchor ≤ 现有照片锚点：旧照片不覆盖新照片。
    RejectedStaleAnchor,
    /// anchor < 窗口起点：anchor 之后的中段字节已被 front-drop 丢弃。
    RejectedAnchorGap,
    /// anchor > 当前 pushed_seq：声称渲染了尚未产生的字节。
    RejectedFutureAnchor,
    /// snapshot_ansi 超过 8MB 上限。
    RejectedTooLarge,
}

/// 终端退出事件
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalExit {
    pub session_id: String,
    pub exit_code: i32,
}
