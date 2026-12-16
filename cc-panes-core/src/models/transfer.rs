//! 手机 ⇄ 电脑文件传输记录（docs/119）。
//!
//! JSON 形状是三端（cc-panes-web / iOS / Android）共用的接口约定，字段 camelCase。
//! `delivered` 不落盘：列表接口按调用方设备由 `delivered_to` 现算。

use serde::{Deserialize, Serialize};

/// 默认保留时长：7 天。
pub const TRANSFER_TTL_MS: i64 = 7 * 24 * 60 * 60 * 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TransferDirection {
    /// 电脑 → 手机：只记源文件路径，不复制。
    ToPhone,
    /// 手机 → 电脑：上传内容已落盘到 uploads 目录。
    ToComputer,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TransferSender {
    Desktop,
    Agent,
    Cli,
    Device,
}

impl TransferSender {
    /// 外部传入的 sender 字符串；未知值按桌面处理。
    pub fn parse(raw: Option<&str>) -> Self {
        match raw.map(str::trim) {
            Some("agent") => Self::Agent,
            Some("cli") => Self::Cli,
            Some("device") => Self::Device,
            _ => Self::Desktop,
        }
    }
}

/// 落盘记录（`<data_dir>/transfers/records/<id>.json`）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TransferRecord {
    pub id: String,
    pub direction: TransferDirection,
    pub file_name: String,
    pub size: u64,
    pub mime_type: String,
    /// toPhone = 源文件；toComputer = 保存位置。
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    pub sender: TransferSender,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sender_label: Option<String>,
    /// toPhone：None = 所有已配对设备。
    #[serde(default)]
    pub target_device_id: Option<String>,
    /// toComputer：上传的设备。
    #[serde(default)]
    pub source_device_id: Option<String>,
    /// toComputer：上传时带的会话 id（客户端自行决定是否把路径发进会话）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    pub created_at: i64,
    pub expires_at: i64,
    /// 创建时源文件的修改时间（毫秒）；toComputer 为保存时间。
    #[serde(default)]
    pub source_mtime: Option<i64>,
    /// 已 ack 的设备 id。
    #[serde(default)]
    pub delivered_to: Vec<String>,
    /// web 进程推送完成的时间（只 toPhone）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pushed_at: Option<i64>,
}

impl TransferRecord {
    pub fn is_expired_at(&self, now_ms: i64) -> bool {
        self.expires_at <= now_ms
    }

    /// 设备令牌调用方能看见：toPhone、目标是它或全部、未过期。
    pub fn visible_to_device(&self, device_id: &str, now_ms: i64) -> bool {
        self.direction == TransferDirection::ToPhone
            && !self.is_expired_at(now_ms)
            && self
                .target_device_id
                .as_deref()
                .is_none_or(|target| target == device_id)
    }

    pub fn view(&self, caller_device_id: Option<&str>) -> TransferView {
        let delivered = match caller_device_id {
            Some(device) => self.delivered_to.iter().any(|d| d == device),
            None => !self.delivered_to.is_empty(),
        };
        TransferView {
            record: self.clone(),
            delivered,
        }
    }
}

/// 接口返回的形状：记录 + 按调用方算出的 `delivered`。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TransferView {
    #[serde(flatten)]
    pub record: TransferRecord,
    pub delivered: bool,
}

/// 人类可读大小（推送正文 / 通知用）：1.2 MB、980 KB、12 B。
pub fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else if value >= 100.0 {
        format!("{value:.0} {}", UNITS[unit])
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

#[cfg(test)]
#[path = "transfer_tests.rs"]
mod tests;
