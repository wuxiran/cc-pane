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
mod tests {
    use super::*;

    fn record(direction: TransferDirection, target: Option<&str>) -> TransferRecord {
        TransferRecord {
            id: "t1".into(),
            direction,
            file_name: "a.pdf".into(),
            size: 10,
            mime_type: "application/pdf".into(),
            path: "/tmp/a.pdf".into(),
            note: None,
            sender: TransferSender::Desktop,
            sender_label: None,
            target_device_id: target.map(str::to_string),
            source_device_id: None,
            session_id: None,
            created_at: 0,
            expires_at: 1000,
            source_mtime: None,
            delivered_to: vec!["dev-a".into()],
            pushed_at: None,
        }
    }

    #[test]
    fn visibility_follows_direction_target_and_expiry() {
        let all = record(TransferDirection::ToPhone, None);
        assert!(all.visible_to_device("dev-x", 10));
        assert!(!all.visible_to_device("dev-x", 1000), "expired");
        let targeted = record(TransferDirection::ToPhone, Some("dev-a"));
        assert!(targeted.visible_to_device("dev-a", 10));
        assert!(!targeted.visible_to_device("dev-b", 10));
        assert!(!record(TransferDirection::ToComputer, None).visible_to_device("dev-a", 10));
    }

    #[test]
    fn view_computes_delivered_per_caller_and_serializes_camel_case() {
        let r = record(TransferDirection::ToPhone, None);
        assert!(r.view(Some("dev-a")).delivered);
        assert!(!r.view(Some("dev-b")).delivered);
        assert!(r.view(None).delivered);
        let json = serde_json::to_value(r.view(Some("dev-b"))).unwrap();
        assert_eq!(json["direction"], "toPhone");
        assert_eq!(json["fileName"], "a.pdf");
        assert_eq!(json["mimeType"], "application/pdf");
        assert_eq!(json["sender"], "desktop");
        assert_eq!(json["targetDeviceId"], serde_json::Value::Null);
        assert_eq!(json["delivered"], false);
        assert!(json.get("note").is_none());
    }

    #[test]
    fn human_size_scales_units() {
        assert_eq!(human_size(12), "12 B");
        assert_eq!(human_size(2048), "2.0 KB");
        assert_eq!(human_size(5 * 1024 * 1024 + 300 * 1024), "5.3 MB");
        assert_eq!(human_size(200 * 1024 * 1024), "200 MB");
    }

    #[test]
    fn sender_parse_defaults_to_desktop() {
        assert_eq!(TransferSender::parse(Some("agent")), TransferSender::Agent);
        assert_eq!(TransferSender::parse(Some("cli")), TransferSender::Cli);
        assert_eq!(
            TransferSender::parse(Some("weird")),
            TransferSender::Desktop
        );
        assert_eq!(TransferSender::parse(None), TransferSender::Desktop);
    }
}
