//! 宿主层用到的纯数据模型：checkpoint / replay / recovery 快照、PTY 几何、投递水位。
//!
//! 原在 `cc_panes_core::models::terminal`，随宿主搬进本 crate（宿主不能反向依赖 core）；
//! core 原路径 re-export，serde 形状（字段名 / tag / rename）一字未改，线上格式不变。

use serde::{Deserialize, Serialize};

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
