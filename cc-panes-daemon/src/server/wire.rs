//! daemon HTTP / WS 接口的请求与响应类型。

use super::*;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DaemonStatus {
    pub status: String,
    pub version: String,
    #[serde(default)]
    pub binary_sha256: Option<String>,
    pub pid: u32,
    pub addr: String,
    pub started_at: u64,
    pub session_count: usize,
    /// 旧 daemon 响应无此字段时反序列化为 0（serde default）
    #[serde(default)]
    pub desktop_client_count: usize,
    /// 本 daemon 是否支持会话写权限租约（docs/61 阶段 2）。
    /// 旧 daemon 没有这个字段，客户端 deserialize 成 None → 视为不支持，
    /// 据此禁用自动接管（评审 #11：404 只保证"不报错"，不等于有互斥）。
    pub claims_supported: bool,
    /// 保持唤醒状态；旧 daemon 无此字段。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keep_awake: Option<KeepAwakeStatus>,
    /// daemon 能力（docs/123 §4.1）。本版本起声明 `orchestrator_host_v1`。
    #[serde(default)]
    pub capabilities: Vec<String>,
    /// 编排宿主状态（docs/123 §3.7）；旧 daemon 无此字段。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub orchestrator: Option<DaemonOrchestratorStatus>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct HealthResponse {
    pub status: String,
    pub service: String,
    pub pid: u32,
    pub started_at: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ShutdownResponse {
    pub accepted: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DaemonManifest {
    pub addr: String,
    pub token: String,
    pub pid: u32,
    pub started_at: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateSessionRequest {
    #[serde(flatten)]
    pub core: PartialCreateSessionRequest,
    pub cwd: Option<String>,
    /// app 的 Tauri 资源目录（docs/110 批 1）：daemon 进程自己拿不到，可移植技能提示词与
    /// 托管 Pi 技能发布都依赖它。
    #[serde(default)]
    pub sidecar_resource_dir: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PartialCreateSessionRequest {
    pub launch_id: Option<String>,
    pub project_path: Option<String>,
    #[serde(default)]
    pub launch_cwd: Option<String>,
    pub cols: Option<u16>,
    pub rows: Option<u16>,
    pub workspace_name: Option<String>,
    pub provider_id: Option<String>,
    #[serde(default)]
    pub provider_account_id: Option<String>,
    pub model_id: Option<String>,
    #[serde(default)]
    pub provider_selection: LaunchProviderSelection,
    pub launch_profile_id: Option<String>,
    pub workspace_path: Option<String>,
    pub workspace_snapshot_id: Option<String>,
    pub origin_layout_id: Option<String>,
    pub origin_tab_id: Option<String>,
    pub origin_terminal_pane_id: Option<String>,
    pub expected_saved_session_id: Option<String>,
    #[serde(default)]
    pub launch_claude: bool,
    /// 严格解析：未知 id 报错，不回落到 Claude（见 core `deserialize_live_cli_tool`）。
    #[serde(
        default,
        deserialize_with = "cc_panes_core::models::deserialize_live_cli_tool"
    )]
    pub cli_tool: CliTool,
    pub resume_id: Option<String>,
    #[serde(default)]
    pub skip_mcp: bool,
    pub append_system_prompt: Option<String>,
    #[serde(default, alias = "prompt")]
    pub initial_prompt: Option<String>,
    #[serde(default)]
    pub yolo_mode: Option<bool>,
    #[serde(default)]
    pub adapter_options: Option<HashMap<String, serde_json::Value>>,
    #[serde(default)]
    pub extra_env: Option<HashMap<String, String>>,
    #[serde(default)]
    pub ssh: Option<SshConnectionInfo>,
    #[serde(default)]
    pub wsl: Option<WslLaunchInfo>,
    /// 调用方附加的 HTTP MCP（只作用于这一次启动；校验在 core 创建会话时做）。
    #[serde(default)]
    pub extra_mcp_servers: Vec<cc_panes_core::models::ExtraMcpServer>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateSessionResponse {
    pub session_id: String,
    #[serde(default)]
    pub reused_existing: bool,
    #[serde(default)]
    pub resolved_model_id: Option<String>,
    #[serde(default)]
    pub resolved_account_id: Option<String>,
    /// 实际用的供应商，和 `resolved_account_id` 成对。
    #[serde(default)]
    pub resolved_provider_id: Option<String>,
    /// 启动时发给 CLI 的对话 id。桌面没开时没人听 control 事件，调用方靠它落库。
    #[serde(default)]
    pub issued_resume_id: Option<String>,
    /// 适配器的非致命启动提示（请求的模型 / 推理强度没有原样生效等），回给启动方。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub launch_warnings: Vec<String>,
}

#[derive(Deserialize)]
pub struct ResizeRequest {
    pub cols: u16,
    pub rows: u16,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WriteRequest {
    pub data: String,
    /// `"system"` = 前端代答的终端查询回复（CPR / DA / OSC 颜色）；`"paste"` = 放进输入框、
    /// 不回车。缺省视为用户输入。
    /// 两者待遇相反：回显开着时按键**应该**回显，代答回复必须抑制。
    #[serde(default)]
    pub source: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubmitRequest {
    pub text: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TemporarySshPasswordRequest {
    pub machine_id: String,
    pub password: String,
}

/// 桌面主程序读好的供应商密钥（钥匙串条目名 → 明文）。只进 daemon 内存。
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TemporaryProviderSecretsRequest {
    pub entries: HashMap<String, String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OutputQuery {
    pub lines: Option<usize>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HookStatusRequest {
    pub status: SessionStatus,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FindByLaunchResponse {
    pub session_id: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClaimRequest {
    /// 申请方实例身份。也可以走 `X-CC-Panes-Instance` 头。
    #[serde(default)]
    pub app_instance_id: Option<String>,
    /// 租约时长，缺省 30s，服务端 clamp 到 [5s, 300s]
    #[serde(default)]
    pub ttl_ms: Option<u64>,
    /// 强制抢占：无视现持有者直接转移写租约。字段可缺失（旧客户端 = false）。
    ///
    /// 兼容：旧 daemon 不认识此字段会静默忽略、按普通 claim 裁决——被他人持有时回 409。
    /// 新 daemon 对 force 请求**永不回 409**，所以客户端把「force 请求得到 409」判为
    /// daemon 不支持强制抢占（`FORCE_CLAIM_UNSUPPORTED`），而不是误报成功。
    #[serde(default)]
    pub force: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ClaimResponse {
    pub session_id: String,
    pub owner: String,
    pub granted: bool,
    /// 仅 force 请求回填：被顶掉的前任持有者（无人持有/过期/本就是自己 = None）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_owner: Option<String>,
    /// 仅 force 请求回填 `true`，证明 daemon 认识并执行了 force（旧 daemon 不会有此字段）。
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub forced: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WsQuery {
    pub token: Option<String>,
    /// 订阅方实例身份（可缺失=匿名旧客户端）。决定这条连接能不能写。
    pub instance_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ControlWsQuery {
    pub token: Option<String>,
    /// 客户端类型：desktop（默认，计入 desktopClientCount）/ web（不计入）
    pub kind: Option<String>,
    /// 订阅方实例身份（与 per-session WS 的 instanceId 同源）。hidden 闸门
    /// 按它把本连接的上报关联到该实例的全部会话订阅；缺失=旧客户端，
    /// 上报无法关联（闸门对其不生效）。
    pub instance_id: Option<String>,
}
