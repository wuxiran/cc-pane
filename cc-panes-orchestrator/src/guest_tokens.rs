//! 编排 MCP 的访客令牌（远程调用方，docs/111 direct 设备）。
//!
//! 本机在另一台电脑的 CC-Panes 上起 Claude 会话时，给那个会话签一枚只对 `/mcp`（core 面）
//! 有效的令牌，让它能回连本机编排（如 `message_tab` 本机标签）。一枚令牌绑定一次启动：
//! 调用方身份就是授权里的 `launch_id`，请求 URL 上的 `launchId` 一律不认（见
//! `crate::remote_access`）。
//!
//! 只存 SHA-256 摘要，落盘到 `<data_dir>/orchestrator-guest-tokens.json`（原子写 + 跨进程
//! 写锁，与 `device-tokens.json` 同一套约定），桌面重启后远端会话的 MCP 配置仍然有效。
//! 读路径按文件 mtime / 长度热重载：daemon 宿主也读同一份文件，能看到桌面新签的令牌。

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

use anyhow::{Context, Result};
use cc_panes_core::services::device_token_service::{constant_time_eq, sha256_hex};
use cc_panes_core::utils::atomic_file::write_atomic;
use rand::{rngs::OsRng, RngCore};
use serde::{Deserialize, Serialize};

/// 访客令牌前缀：鉴权据此先分流，主令牌（32 位 hex）不可能以它开头。
pub const GUEST_TOKEN_PREFIX: &str = "ccp_guest_";
/// 持久化文件名（数据目录内）。
pub const GUEST_TOKENS_FILE: &str = "orchestrator-guest-tokens.json";
/// 令牌随机部分的字节数（hex 编码后 64 个字符）。
const GUEST_TOKEN_RANDOM_BYTES: usize = 32;
const FILE_VERSION: u32 = 1;

/// 签发请求：哪台设备上的哪次启动，以及给人看的名字（消息来源头里显示）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GuestGrantRequest {
    pub device_id: String,
    pub launch_id: String,
    pub label: String,
}

/// 一条有效授权（不含令牌本身）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GuestGrant {
    pub device_id: String,
    pub launch_id: String,
    pub label: String,
    /// RFC 3339。
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GuestTokenRecord {
    token_sha256: String,
    #[serde(flatten)]
    grant: GuestGrant,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct GuestTokenFile {
    #[serde(default)]
    version: u32,
    #[serde(default)]
    tokens: Vec<GuestTokenRecord>,
}

#[derive(Default)]
struct Cache {
    /// 上次读到的文件指纹；`None` = 下次必须重读。
    fingerprint: Option<(Option<SystemTime>, u64)>,
    records: Vec<GuestTokenRecord>,
}

/// 访客令牌登记簿。`path = None` 是纯内存版（测试 / 不落盘的宿主）。
pub struct GuestTokenRegistry {
    path: Option<PathBuf>,
    cache: Mutex<Cache>,
    /// 进程内串行化读-改-写。
    write_lock: Mutex<()>,
}

impl GuestTokenRegistry {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path: Some(path),
            cache: Mutex::new(Cache::default()),
            write_lock: Mutex::new(()),
        }
    }

    pub fn in_data_dir(data_dir: &Path) -> Self {
        Self::new(data_dir.join(GUEST_TOKENS_FILE))
    }

    pub fn in_memory() -> Self {
        Self {
            path: None,
            cache: Mutex::new(Cache::default()),
            write_lock: Mutex::new(()),
        }
    }

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// 签发一枚新令牌并落盘，返回**唯一一次**可见的明文。同一 `launch_id` 的旧令牌作废
    /// （一次启动只认最新的一枚）。
    pub fn issue(&self, request: GuestGrantRequest) -> Result<String> {
        let grant = normalize_request(request)?;
        let token = generate_guest_token();
        let record = GuestTokenRecord {
            token_sha256: sha256_hex(&token),
            grant,
        };
        self.update(|records| {
            records.retain(|existing| existing.grant.launch_id != record.grant.launch_id);
            records.push(record);
            1
        })?;
        Ok(token)
    }

    /// 按令牌查授权：前缀不对直接 `None`；摘要常量时间比较。
    pub fn lookup(&self, token: &str) -> Option<GuestGrant> {
        let token = token.trim();
        if !token.starts_with(GUEST_TOKEN_PREFIX) {
            return None;
        }
        let digest = sha256_hex(token);
        let records = self.load();
        let mut found = None;
        // 不提前退出：比较次数与命中位置无关。
        for record in records {
            if constant_time_eq(record.token_sha256.as_bytes(), digest.as_bytes())
                && found.is_none()
            {
                found = Some(record.grant);
            }
        }
        found
    }

    /// 吊销某次启动的令牌，返回吊销条数。
    pub fn revoke_launch(&self, launch_id: &str) -> Result<usize> {
        let launch_id = launch_id.trim();
        self.update(|records| {
            let before = records.len();
            records.retain(|record| record.grant.launch_id != launch_id);
            before - records.len()
        })
    }

    /// 吊销某台设备的全部令牌，返回吊销条数。
    pub fn revoke_device(&self, device_id: &str) -> Result<usize> {
        let device_id = device_id.trim();
        self.update(|records| {
            let before = records.len();
            records.retain(|record| record.grant.device_id != device_id);
            before - records.len()
        })
    }

    /// 当前全部授权（不含摘要）。
    pub fn list(&self) -> Vec<GuestGrant> {
        self.load().into_iter().map(|record| record.grant).collect()
    }

    fn update(&self, mutate: impl FnOnce(&mut Vec<GuestTokenRecord>) -> usize) -> Result<usize> {
        let _guard = self
            .write_lock
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let Some(path) = self.path.as_deref() else {
            let mut cache = self.cache.lock().unwrap_or_else(|error| error.into_inner());
            return Ok(mutate(&mut cache.records));
        };
        let _disk = lock_updates(path)?;
        let mut records = read_file(path)?.tokens;
        let changed = mutate(&mut records);
        if changed == 0 {
            return Ok(0);
        }
        let file = GuestTokenFile {
            version: FILE_VERSION,
            tokens: records,
        };
        write_atomic(path, serde_json::to_string_pretty(&file)?)
            .with_context(|| format!("write {}", path.display()))?;
        let mut cache = self.cache.lock().unwrap_or_else(|error| error.into_inner());
        cache.records = file.tokens;
        cache.fingerprint = None;
        Ok(changed)
    }

    fn load(&self) -> Vec<GuestTokenRecord> {
        let mut cache = self.cache.lock().unwrap_or_else(|error| error.into_inner());
        let Some(path) = self.path.as_deref() else {
            return cache.records.clone();
        };
        let fingerprint = std::fs::metadata(path)
            .map(|meta| (meta.modified().ok(), meta.len()))
            .unwrap_or((None, 0));
        if cache.fingerprint != Some(fingerprint) {
            match read_file(path) {
                Ok(file) => cache.records = file.tokens,
                Err(error) => {
                    // 文件坏了宁可全部拒绝，也不沿用可能已吊销的旧缓存。
                    tracing::warn!(%error, path = %path.display(), "guest token file unreadable");
                    cache.records.clear();
                }
            }
            cache.fingerprint = Some(fingerprint);
        }
        cache.records.clone()
    }
}

fn normalize_request(request: GuestGrantRequest) -> Result<GuestGrant> {
    let device_id = request.device_id.trim().to_string();
    let launch_id = request.launch_id.trim().to_string();
    anyhow::ensure!(!device_id.is_empty(), "guest grant needs a device id");
    anyhow::ensure!(!launch_id.is_empty(), "guest grant needs a launch id");
    let label = request.label.trim();
    let label = if label.is_empty() {
        device_id.clone()
    } else {
        label.to_string()
    };
    Ok(GuestGrant {
        device_id,
        launch_id,
        label,
        created_at: chrono::Utc::now().to_rfc3339(),
    })
}

fn generate_guest_token() -> String {
    let mut bytes = [0_u8; GUEST_TOKEN_RANDOM_BYTES];
    OsRng.fill_bytes(&mut bytes);
    let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    format!("{GUEST_TOKEN_PREFIX}{hex}")
}

/// 跨进程串行化读-改-写（原子 rename 只保护读者不读到半截文件）。
fn lock_updates(path: &Path) -> Result<std::fs::File> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path.with_extension("json.write-lock"))?;
    file.lock()?;
    Ok(file)
}

fn read_file(path: &Path) -> Result<GuestTokenFile> {
    match std::fs::read_to_string(path) {
        Ok(text) if text.trim().is_empty() => Ok(GuestTokenFile::default()),
        Ok(text) => {
            serde_json::from_str(&text).with_context(|| format!("invalid {}", path.display()))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(GuestTokenFile::default()),
        Err(error) => Err(error).with_context(|| format!("read {}", path.display())),
    }
}

#[cfg(test)]
#[path = "guest_tokens_tests.rs"]
mod tests;
