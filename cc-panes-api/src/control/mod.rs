//! control WS 协议 v1：daemon ↔ 桌面 UI 提供者（docs/123 §4）。
//!
//! 这是路线 B 的消息族，和终端 daemon 既有的 control 消息（`hiddenSessions`、
//! `sessionKilled`……，契约表在 `cc_panes_core::services::boundary_events`）共用
//! 同一条 `/ws/control` 连接，但各自解析：
//! - 双方都先用本模块的 [`ControlUplink::parse`] / [`ControlDownlink::parse`] 试一次；
//!   类型不属于本协议时返回 `Ok(None)`，调用方再交给旧解析器。
//! - 旧对端只有旧解析器，它们的 `#[serde(other)] Unknown` 会把本协议的消息全部
//!   静默忽略——这正是兼容的前提（docs/123 §7「规则汇总」），双侧都有测试锁住。
//!
//! 字段规则：除了消息自身的标识（`callId` 等）以外，新增字段一律可缺省；
//! 缺失时降级，不能当成失败（CLAUDE.md「status / hello 字段可缺失」）。

mod messages;
mod snapshot;

#[cfg(any(test, feature = "fixtures"))]
pub mod fixtures;

#[cfg(test)]
mod tests;

pub use messages::*;
pub use snapshot::*;

/// control 协议版本。hello / welcome 都带它；对端更高时按自己认识的子集工作。
pub const CONTROL_PROTOCOL_VERSION: u32 = 1;

/// 编排协议版本（docs/123 §3.3 / Q4：协议号更高的一方当宿主，相同时 daemon 当）。
pub const ORCHESTRATOR_PROTOCOL_VERSION: u32 = 1;

/// hello / welcome 里声明的能力。
pub mod capabilities {
    /// 桌面能执行 `uiCall`（docs/123 §4.2）。
    pub const UI_PROVIDER_V1: &str = "ui_provider_v1";
    /// 桌面认识 W1 租约：没有租约时不自己驱动、把编排写入交给宿主（§5.5）。
    /// **只有真的实现了租约语义的桌面才能声明**——daemon 只在所有在线桌面都声明了
    /// 它时才驱动（docs/121 §4.5 W6）。S7 的桌面不声明。
    pub const WORKFLOW_LEASE_V1: &str = "workflow_lease_v1";
    /// 桌面认识 `orchestratorEvent` 下行，会按原事件名转成本地事件。
    pub const ORCHESTRATOR_EVENT_V1: &str = "orchestrator_event_v1";
    /// 执行握手（docs/123 §4.2「执行握手」）：`uiCall` → `uiAccept` → `uiGo` / `uiCancel`，
    /// 桌面只在收到 `uiGo` 后执行。hello 与 welcome **双方都声明**才算协商成功：
    /// - daemon 拒绝没声明它的桌面（welcome `accepted = false`），从不等旧桌面的 `uiAccept`；
    /// - 桌面在 welcome 没声明它时（旧 daemon）对每个 `uiCall` 立刻回 `uiBusy`，
    ///   从不等旧 daemon 的 `uiGo`，也不在没有握手的情况下执行。
    pub const UI_CALL_HANDSHAKE_V1: &str = "ui_call_handshake_v1";
    /// 桌面参与宿主协调（docs/123 §3.4，route B S8a）：`auto` 下先看租约再决定起不起自己的
    /// 编排监听，daemon 是宿主时不起。**没声明它的桌面会无条件 `start()`**（S7 首版、
    /// S8a 之前的 dev），daemon 必须把它当旧桌面让出——发了 hello 不等于会协调。
    pub const HOST_COORDINATION_V1: &str = "host_coordination_v1";
}

/// UI 工具转发失败时返回给 MCP 调用方的错误码（docs/123 §4.2）。
pub mod codes {
    /// 没有已注册的 primary UI 提供者。
    pub const DESKTOP_NOT_RUNNING: &str = "DESKTOP_NOT_RUNNING";
    /// 桌面回了 `uiBusy`（前端未就绪等）。
    pub const DESKTOP_NOT_READY: &str = "DESKTOP_NOT_READY";
    /// 发往桌面的定向队列已满。**绝不静默丢弃**：调用方立刻拿到这个错误。
    pub const DESKTOP_BUSY: &str = "DESKTOP_BUSY";
    /// 调用途中连接断开。结果未知（`browser_click` 之类不幂等），不自动重试。
    pub const DESKTOP_DISCONNECTED: &str = "DESKTOP_DISCONNECTED";
    /// 调用在接单窗口内没拿到 `uiGo`。**保证没有执行**：daemon 报出它之后，
    /// 桌面对这个调用只会收到 `uiCancel`，永远收不到 `uiGo`。
    pub const UI_CALL_TIMEOUT: &str = "UI_CALL_TIMEOUT";
    /// 已经放行（`uiGo`）但在执行期限 + 宽限内没有结果，或桌面执行到期放弃。
    /// **可能已经执行**（部分或全部），调用方必须按结果未知处理，不能当成没执行而重试。
    pub const UI_CALL_EXECUTION_TIMEOUT: &str = "UI_CALL_EXECUTION_TIMEOUT";
    /// 桌面执行了工具但工具本身报错（`uiResult.ok = false` 且没带错误体时的兜底码）。
    pub const UI_TOOL_FAILED: &str = "UI_TOOL_FAILED";
}

/// 取出 JSON 文本的 `type` 字段，用来判断消息属不属于本协议。
///
/// 不用 `#[serde(other)]`：那样「类型认识但字段坏了」和「类型不认识」会混在一起，
/// 前者应当报错留痕，后者应当交给旧解析器。
fn message_type(text: &str) -> serde_json::Result<String> {
    #[derive(serde::Deserialize)]
    struct Tag {
        #[serde(rename = "type")]
        kind: String,
    }
    serde_json::from_str::<Tag>(text).map(|tag| tag.kind)
}
