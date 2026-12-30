//! APNs 发送器：HTTP/2 + 基于令牌的鉴权（ES256 JWT，.p8 私钥）。
//!
//! 配置（任一来源齐全即启用；环境变量逐项覆盖文件）：
//! - 文件 `<data_dir>/push/apns.json`：`{"keyPath": "...p8", "keyId": "ABC123DEFG", "teamId": "TEAM123456", "bundleId": "com.example.app"}`
//!   （`keyPath` 可写相对路径，相对 `<data_dir>/push/`；`bundleId` 可省，缺省用手机登记时报的 bundle id）
//! - 环境变量 `CCPANES_APNS_KEY_PATH` / `CCPANES_APNS_KEY_ID` / `CCPANES_APNS_TEAM_ID` / `CCPANES_APNS_BUNDLE_ID`
//!
//! 私钥内容与签出的 JWT 都不进日志。

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use aws_lc_rs::rand::SystemRandom;
use aws_lc_rs::signature::{EcdsaKeyPair, ECDSA_P256_SHA256_FIXED_SIGNING};
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use base64::Engine as _;
use parking_lot::Mutex;
use serde::Deserialize;

use super::store::ApnsEnvironment;

pub const CONFIG_FILE: &str = "apns.json";
/// Apple 要求令牌不超过 1 小时、刷新不快于 20 分钟：取 50 分钟。
const TOKEN_TTL: Duration = Duration::from_secs(50 * 60);

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct ConfigFile {
    key_path: Option<String>,
    key_id: Option<String>,
    team_id: Option<String>,
    bundle_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApnsConfig {
    pub key_path: PathBuf,
    pub key_id: String,
    pub team_id: String,
    pub bundle_id: Option<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum ConfigError {
    /// 没配：文件不存在、环境变量也没给。
    Missing,
    /// 配了一半 / 格式错。
    Invalid(String),
}

fn non_empty(value: Option<String>) -> Option<String> {
    value
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

/// 读配置。`env` 便于单测注入。
pub fn load_config(
    push_dir: &Path,
    env: impl Fn(&str) -> Option<String>,
) -> Result<ApnsConfig, ConfigError> {
    let path = push_dir.join(CONFIG_FILE);
    let file = match std::fs::read(&path) {
        Ok(bytes) => serde_json::from_slice::<ConfigFile>(&bytes)
            .map_err(|error| ConfigError::Invalid(format!("{CONFIG_FILE}: {error}")))?,
        Err(_) => ConfigFile::default(),
    };
    let key_path = non_empty(env("CCPANES_APNS_KEY_PATH")).or(non_empty(file.key_path));
    let key_id = non_empty(env("CCPANES_APNS_KEY_ID")).or(non_empty(file.key_id));
    let team_id = non_empty(env("CCPANES_APNS_TEAM_ID")).or(non_empty(file.team_id));
    let bundle_id = non_empty(env("CCPANES_APNS_BUNDLE_ID")).or(non_empty(file.bundle_id));
    match (key_path, key_id, team_id) {
        (None, None, None) => Err(ConfigError::Missing),
        (Some(key_path), Some(key_id), Some(team_id)) => {
            let key_path = PathBuf::from(key_path);
            let key_path = if key_path.is_absolute() {
                key_path
            } else {
                push_dir.join(key_path)
            };
            Ok(ApnsConfig {
                key_path,
                key_id,
                team_id,
                bundle_id,
            })
        }
        _ => Err(ConfigError::Invalid(
            "keyPath, keyId and teamId are all required".into(),
        )),
    }
}

/// PEM（`-----BEGIN PRIVATE KEY-----`）→ PKCS#8 DER。Apple 下发的 .p8 就是这个格式。
pub fn pem_to_der(pem: &str) -> Result<Vec<u8>, String> {
    let body: String = pem
        .lines()
        .map(str::trim)
        .filter(|line| !line.starts_with("-----") && !line.is_empty())
        .collect();
    if body.is_empty() {
        return Err("key file is empty".into());
    }
    STANDARD
        .decode(body)
        .map_err(|_| "key file is not valid PEM".to_string())
}

pub struct JwtSigner {
    key: EcdsaKeyPair,
    key_id: String,
    team_id: String,
    rng: SystemRandom,
    cached: Mutex<Option<(String, SystemTime)>>,
}

impl JwtSigner {
    pub fn from_pem(pem: &str, key_id: &str, team_id: &str) -> Result<Self, String> {
        let der = pem_to_der(pem)?;
        let key = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &der)
            .map_err(|_| "key is not a P-256 PKCS#8 private key".to_string())?;
        Ok(Self {
            key,
            key_id: key_id.to_string(),
            team_id: team_id.to_string(),
            rng: SystemRandom::new(),
            cached: Mutex::new(None),
        })
    }

    /// 签一个 `iat = issued_at` 的令牌。
    pub fn sign_at(&self, issued_at: SystemTime) -> Result<String, String> {
        let iat = issued_at
            .duration_since(UNIX_EPOCH)
            .map_err(|_| "clock before epoch".to_string())?
            .as_secs();
        let header = serde_json::json!({"alg": "ES256", "kid": self.key_id});
        let claims = serde_json::json!({"iss": self.team_id, "iat": iat});
        let signing_input = format!(
            "{}.{}",
            URL_SAFE_NO_PAD.encode(header.to_string()),
            URL_SAFE_NO_PAD.encode(claims.to_string())
        );
        let signature = self
            .key
            .sign(&self.rng, signing_input.as_bytes())
            .map_err(|_| "signing failed".to_string())?;
        Ok(format!(
            "{signing_input}.{}",
            URL_SAFE_NO_PAD.encode(signature.as_ref())
        ))
    }

    /// 取缓存令牌，过期了重签。
    pub fn token(&self) -> Result<String, String> {
        let now = SystemTime::now();
        let mut cached = self.cached.lock();
        if let Some((token, at)) = cached.as_ref() {
            if now.duration_since(*at).unwrap_or(TOKEN_TTL) < TOKEN_TTL {
                return Ok(token.clone());
            }
        }
        let token = self.sign_at(now)?;
        *cached = Some((token.clone(), now));
        Ok(token)
    }

    /// APNs 回 403 ExpiredProviderToken 时丢掉缓存。
    pub fn invalidate(&self) {
        *self.cached.lock() = None;
    }
}

/// 推送内容（已组好的标题 / 正文 / 跳转数据）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notification {
    pub title: String,
    pub body: String,
    pub session_id: String,
    pub category: String,
    pub computer_instance_id: Option<String>,
    /// 附加到负载顶层的自定义字段（文件传输：`{"type":"transfer","transferId":…}`）。
    pub extra: Option<serde_json::Map<String, serde_json::Value>>,
    /// `aps.content-available: 1`：让 App 在后台被唤醒去拉取（文件传输用）。
    pub content_available: bool,
}

/// 非会话推送（文件传输）的 `thread-id`：没有会话可归组时统一归到这里。
pub const TRANSFER_THREAD_ID: &str = "cc-panes-transfers";

/// APNs JSON 负载：`thread-id` 按会话归组；自定义字段供 App 点开时跳转。
/// `session_id` 为空（非会话推送）时不带 `sessionId`，免得 App 当成会话去打开。
pub fn build_payload(notification: &Notification) -> serde_json::Value {
    let thread = if notification.session_id.is_empty() {
        TRANSFER_THREAD_ID
    } else {
        notification.session_id.as_str()
    };
    let mut payload = serde_json::json!({
        "aps": {
            "alert": {"title": notification.title, "body": notification.body},
            "sound": "default",
            "thread-id": thread,
        },
        "kind": notification.category,
    });
    if !notification.session_id.is_empty() {
        payload["sessionId"] = serde_json::Value::String(notification.session_id.clone());
    }
    if notification.content_available {
        payload["aps"]["content-available"] = serde_json::Value::from(1);
    }
    if let Some(id) = &notification.computer_instance_id {
        payload["computerInstanceId"] = serde_json::Value::String(id.clone());
    }
    if let Some(extra) = &notification.extra {
        for (key, value) in extra {
            if key != "aps" {
                payload[key] = value.clone();
            }
        }
    }
    payload
}

/// 折叠键：文件传输按传输 id，其余按「会话:分类」（APNs 上限 64 字节）。
pub(super) fn collapse_id(notification: &Notification) -> String {
    let mut id = match notification
        .extra
        .as_ref()
        .and_then(|extra| extra.get("transferId"))
        .and_then(|id| id.as_str())
    {
        Some(transfer_id) => format!("transfer:{transfer_id}"),
        None => format!("{}:{}", notification.session_id, notification.category),
    };
    id.truncate(64);
    id
}

#[derive(Debug, PartialEq, Eq)]
pub enum SendOutcome {
    Delivered,
    /// 令牌作废（410 / BadDeviceToken / DeviceTokenNotForTopic）：应删除登记。
    TokenInvalid,
    Failed(String),
}

pub struct ApnsClient {
    http: reqwest::Client,
    signer: JwtSigner,
    pub default_bundle_id: Option<String>,
}

impl ApnsClient {
    pub fn new(config: &ApnsConfig) -> Result<Self, String> {
        let pem = std::fs::read_to_string(&config.key_path)
            .map_err(|error| format!("cannot read APNs key file: {error}"))?;
        let signer = JwtSigner::from_pem(&pem, &config.key_id, &config.team_id)?;
        let http = reqwest::Client::builder()
            .http2_prior_knowledge()
            .timeout(Duration::from_secs(15))
            .build()
            .map_err(|error| format!("cannot build HTTP/2 client: {error}"))?;
        Ok(Self {
            http,
            signer,
            default_bundle_id: config.bundle_id.clone(),
        })
    }

    pub async fn send(
        &self,
        environment: ApnsEnvironment,
        device_token: &str,
        topic: &str,
        notification: &Notification,
    ) -> SendOutcome {
        let jwt = match self.signer.token() {
            Ok(jwt) => jwt,
            Err(error) => return SendOutcome::Failed(error),
        };
        let url = format!("{}/3/device/{device_token}", environment.host());
        let response = self
            .http
            .post(url)
            .header("authorization", format!("bearer {jwt}"))
            .header("apns-topic", topic)
            .header("apns-push-type", "alert")
            .header("apns-priority", "10")
            .header("apns-collapse-id", collapse_id(notification))
            .header("content-type", "application/json")
            .body(build_payload(notification).to_string())
            .send()
            .await;
        let response = match response {
            Ok(response) => response,
            Err(error) => return SendOutcome::Failed(error.to_string()),
        };
        let status = response.status();
        if status.is_success() {
            return SendOutcome::Delivered;
        }
        let reason = response
            .json::<serde_json::Value>()
            .await
            .ok()
            .and_then(|body| body.get("reason")?.as_str().map(str::to_string))
            .unwrap_or_default();
        classify_failure(status.as_u16(), &reason, &self.signer)
    }
}

fn classify_failure(status: u16, reason: &str, signer: &JwtSigner) -> SendOutcome {
    if status == 410 || matches!(reason, "BadDeviceToken" | "DeviceTokenNotForTopic") {
        return SendOutcome::TokenInvalid;
    }
    if reason == "ExpiredProviderToken" {
        signer.invalidate();
    }
    SendOutcome::Failed(format!("APNs {status} {reason}"))
}

#[cfg(test)]
#[path = "apns_tests.rs"]
mod tests;
