//! JavaScript boundary only. The daemon and disk continue to use exact u64 values.
use super::{
    TerminalBufferMode, TerminalCheckpoint, TerminalDeltaResize, TerminalGeometry,
    TerminalRecoverySnapshot,
};
use serde::{Deserialize, Serialize};

mod epoch {
    use serde::{de::Error, Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(value: &u64, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&value.to_string())
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u64, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Input {
            Text(String),
            Legacy(u64),
        }
        match Input::deserialize(deserializer)? {
            Input::Legacy(value) if value <= 9_007_199_254_740_991 => Ok(value),
            Input::Text(value)
                if !value.is_empty()
                    && value.len() <= 20
                    && value.bytes().all(|b| b.is_ascii_digit())
                    && (value == "0" || !value.starts_with('0')) =>
            {
                value.parse().map_err(D::Error::custom)
            }
            _ => Err(D::Error::custom(
                "checkpoint epoch must be an exact decimal string",
            )),
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckpointDto {
    #[serde(with = "epoch")]
    pub checkpoint_epoch: u64,
    pub anchor_seq: u64,
    pub snapshot_ansi: String,
    pub buffer_mode: TerminalBufferMode,
    pub cols: u16,
    pub rows: u16,
    pub checkpointed_at_ms: u64,
}

impl From<TerminalCheckpoint> for CheckpointDto {
    fn from(cp: TerminalCheckpoint) -> Self {
        Self {
            checkpoint_epoch: cp.checkpoint_epoch,
            anchor_seq: cp.anchor_seq,
            snapshot_ansi: cp.snapshot_ansi,
            buffer_mode: cp.buffer_mode,
            cols: cp.cols,
            rows: cp.rows,
            checkpointed_at_ms: cp.checkpointed_at_ms,
        }
    }
}

impl From<CheckpointDto> for TerminalCheckpoint {
    fn from(cp: CheckpointDto) -> Self {
        Self {
            checkpoint_epoch: cp.checkpoint_epoch,
            anchor_seq: cp.anchor_seq,
            snapshot_ansi: cp.snapshot_ansi,
            buffer_mode: cp.buffer_mode,
            cols: cp.cols,
            rows: cp.rows,
            checkpointed_at_ms: cp.checkpointed_at_ms,
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecoverySnapshotDto {
    pub checkpoint: Option<CheckpointDto>,
    pub delta: String,
    pub buffer_mode: TerminalBufferMode,
    pub end_seq: u64,
    #[serde(with = "epoch")]
    pub checkpoint_epoch: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub delta_geometry: Option<TerminalGeometry>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub delta_resizes: Vec<TerminalDeltaResize>,
    /// 按客户端 `sinceSeq` 只返回其后的增量时回显该序号（客户端据此在已有画面上接着写，
    /// 不清屏）；None = 完整快照。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub since_seq: Option<u64>,
}

impl From<TerminalRecoverySnapshot> for RecoverySnapshotDto {
    fn from(snapshot: TerminalRecoverySnapshot) -> Self {
        Self {
            checkpoint: snapshot.checkpoint.map(Into::into),
            delta: snapshot.delta,
            buffer_mode: snapshot.buffer_mode,
            end_seq: snapshot.end_seq,
            checkpoint_epoch: snapshot.checkpoint_epoch,
            delta_geometry: snapshot.delta_geometry,
            delta_resizes: snapshot.delta_resizes,
            since_seq: None,
        }
    }
}

#[cfg(test)]
#[path = "terminal_recovery_dto_tests.rs"]
mod tests;
