//! 手机推送登记：`<data_dir>/push/registrations.json`。
//!
//! 每条登记绑定到一枚已配对的设备令牌（`DeviceTokenRecord.id`）：令牌被吊销后，发送时
//! 按「令牌还在不在」过滤，不会再给已解绑的手机推。APNs 设备令牌是推送凭据，只落本地文件，
//! 日志里只打前几位。

use std::path::{Path, PathBuf};

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

use super::policy::PushWatch;

pub const REGISTRATIONS_FILE: &str = "registrations.json";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ApnsEnvironment {
    Sandbox,
    Production,
}

impl ApnsEnvironment {
    pub fn host(self) -> &'static str {
        match self {
            ApnsEnvironment::Sandbox => "https://api.sandbox.push.apple.com",
            ApnsEnvironment::Production => "https://api.push.apple.com",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PushRegistration {
    /// 已配对设备令牌记录 id（不是令牌本身）。
    pub device_id: String,
    /// APNs 设备令牌（十六进制）。
    pub device_token: String,
    pub platform: String,
    pub environment: ApnsEnvironment,
    pub bundle_id: String,
    pub updated_at: String,
    /// 手机上报的关注范围（`/api/push/watch`）；旧版 App 没有 = 只推需要处理的（见 `policy::wants`）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub watch: Option<PushWatch>,
    /// App 登记时声明能处理的推送种类；没有这个字段 = 旧版 App。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub capabilities: Vec<String>,
}

/// 能打开 Agent 对话的推送（负载 `type: "chat"`）。
pub const CAPABILITY_CHAT: &str = "chat";

impl PushRegistration {
    pub fn supports_chat(&self) -> bool {
        self.capabilities.iter().any(|c| c == CAPABILITY_CHAT)
    }
}

/// 校验 APNs 设备令牌：十六进制、长度合理（当前 64 位十六进制，Apple 说过可能变长）。
pub fn valid_device_token(token: &str) -> bool {
    (32..=200).contains(&token.len()) && token.bytes().all(|b| b.is_ascii_hexdigit())
}

/// 校验 bundle id：反向域名字符集。
pub fn valid_bundle_id(bundle_id: &str) -> bool {
    !bundle_id.is_empty()
        && bundle_id.len() <= 155
        && bundle_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
}

/// 日志用：只露前 8 位。
pub fn token_hint(token: &str) -> String {
    format!("{}…", &token[..token.len().min(8)])
}

pub struct PushStore {
    path: PathBuf,
    entries: Mutex<Vec<PushRegistration>>,
}

impl PushStore {
    pub fn in_dir(push_dir: &Path) -> Self {
        let path = push_dir.join(REGISTRATIONS_FILE);
        let entries = std::fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Vec<PushRegistration>>(&bytes).ok())
            .unwrap_or_default();
        Self {
            path,
            entries: Mutex::new(entries),
        }
    }

    pub fn list(&self) -> Vec<PushRegistration> {
        self.entries.lock().clone()
    }

    /// 登记或刷新。同一个 APNs 令牌只留一条（手机重配对后换了设备 id 也会覆盖）；
    /// 同一台已配对设备换了 APNs 令牌（重装 App）时替换旧的。
    pub fn upsert(&self, registration: PushRegistration) -> anyhow::Result<()> {
        let mut entries = self.entries.lock();
        let mut registration = registration;
        // 重新登记（令牌刷新）不丢已上报的关注范围
        if registration.watch.is_none() {
            registration.watch = entries
                .iter()
                .find(|entry| {
                    entry.device_token == registration.device_token
                        || entry.device_id == registration.device_id
                })
                .and_then(|entry| entry.watch.clone());
        }
        entries.retain(|entry| {
            entry.device_token != registration.device_token
                && !(entry.device_id == registration.device_id
                    && entry.bundle_id == registration.bundle_id)
        });
        entries.push(registration);
        self.persist(&entries)
    }

    /// 更新某台设备（全部登记）的关注范围。返回更新条数（0 = 还没登记）。
    pub fn set_watch(&self, device_id: &str, watch: PushWatch) -> anyhow::Result<usize> {
        let mut entries = self.entries.lock();
        let mut updated = 0;
        for entry in entries
            .iter_mut()
            .filter(|entry| entry.device_id == device_id)
        {
            if entry.watch.as_ref() != Some(&watch) {
                entry.watch = Some(watch.clone());
                updated += 1;
            }
        }
        if updated > 0 {
            self.persist(&entries)?;
        }
        Ok(entries
            .iter()
            .filter(|entry| entry.device_id == device_id)
            .count())
    }

    /// 注销某台设备的登记；`device_token` 给定时只删那一条。返回删除条数。
    pub fn remove_device(
        &self,
        device_id: &str,
        device_token: Option<&str>,
    ) -> anyhow::Result<usize> {
        let mut entries = self.entries.lock();
        let before = entries.len();
        entries.retain(|entry| {
            entry.device_id != device_id
                || device_token.is_some_and(|token| token != entry.device_token)
        });
        let removed = before - entries.len();
        if removed > 0 {
            self.persist(&entries)?;
        }
        Ok(removed)
    }

    /// APNs 回 410 / BadDeviceToken：令牌作废，删掉。
    pub fn remove_token(&self, device_token: &str) -> anyhow::Result<()> {
        let mut entries = self.entries.lock();
        let before = entries.len();
        entries.retain(|entry| entry.device_token != device_token);
        if entries.len() != before {
            self.persist(&entries)?;
        }
        Ok(())
    }

    pub fn has_device(&self, device_id: &str) -> bool {
        self.entries
            .lock()
            .iter()
            .any(|entry| entry.device_id == device_id)
    }

    fn persist(&self, entries: &[PushRegistration]) -> anyhow::Result<()> {
        let body = serde_json::to_vec_pretty(entries)?;
        cc_panes_core::utils::atomic_file::write_atomic(&self.path, body)
    }
}

#[cfg(test)]
#[path = "store_tests.rs"]
mod tests;
