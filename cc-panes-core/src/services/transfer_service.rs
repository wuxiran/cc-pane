//! 手机 ⇄ 电脑文件传输记录的存取（docs/119）。
//!
//! 桌面 app（文件树「发到手机」/ MCP `send_to_phone`）与 cc-panes-web 进程（下载 / ack /
//! 上传 / 推送）是两个进程，跨进程没有锁。所以**一条记录一个文件**
//! （`<data_dir>/transfers/records/<id>.json`）：
//! - 新建只写新文件，删除只删文件，两进程互不覆盖；
//! - 读-改-写（ack、推送标记）只发生在 web 进程里，用进程内锁串行化。
//!
//! toPhone 不复制源文件，只记路径 + 创建时的 size / mtime；源文件没了由下载接口报 410。

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use anyhow::{Context, Result};

use crate::models::transfer::{TransferDirection, TransferRecord, TransferSender, TRANSFER_TTL_MS};
use crate::utils::atomic_file::write_atomic;

pub const TRANSFERS_DIR: &str = "transfers";
const RECORDS_DIR: &str = "records";

/// 电脑侧新建 toPhone 的入参（HTTP / MCP / CLI / 桌面 UI 共用）。
#[derive(Debug, Clone, Default)]
pub struct CreateToPhone {
    pub path: String,
    pub device_id: Option<String>,
    pub note: Option<String>,
    pub sender: Option<String>,
    pub sender_label: Option<String>,
}

/// 新建失败的原因（HTTP 层据此给 400 / 404）。
#[derive(Debug)]
pub enum TransferError {
    /// 源文件不存在。
    NotFound(String),
    /// 存在但不是普通文件（目录、设备文件……）。
    NotAFile(String),
    Invalid(String),
    Io(anyhow::Error),
}

impl std::fmt::Display for TransferError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotFound(path) => write!(f, "File not found: {path}"),
            Self::NotAFile(path) => write!(f, "Not a regular file: {path}"),
            Self::Invalid(message) => write!(f, "{message}"),
            Self::Io(error) => write!(f, "{error:#}"),
        }
    }
}

impl std::error::Error for TransferError {}

pub struct TransferService {
    dir: PathBuf,
    /// 进程内串行化读-改-写。
    lock: Mutex<()>,
}

/// 记录 id 只认 uuid 字符集：拼进文件名前先挡掉 `..` / 分隔符。
pub fn is_valid_transfer_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.chars().all(|c| c.is_ascii_hexdigit() || c == '-')
}

/// 新记录 id（uuid v4）。
pub fn new_transfer_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

pub fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn mtime_ms(metadata: &std::fs::Metadata) -> Option<i64> {
    let modified = metadata.modified().ok()?;
    let since = modified.duration_since(std::time::UNIX_EPOCH).ok()?;
    i64::try_from(since.as_millis()).ok()
}

/// 按扩展名猜 MIME，猜不到用 `application/octet-stream`。
pub fn guess_mime(file_name: &str) -> String {
    mime_guess::from_path(file_name)
        .first_raw()
        .unwrap_or("application/octet-stream")
        .to_string()
}

fn clean_optional(value: Option<String>, max_chars: usize) -> Option<String> {
    value
        .map(|v| v.trim().chars().take(max_chars).collect::<String>())
        .filter(|v| !v.is_empty())
}

impl TransferService {
    /// `dir` = `<data_dir>/transfers`。
    pub fn new(dir: PathBuf) -> Self {
        Self {
            dir,
            lock: Mutex::new(()),
        }
    }

    pub fn in_data_dir(data_dir: &Path) -> Self {
        Self::new(data_dir.join(TRANSFERS_DIR))
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn records_dir(&self) -> PathBuf {
        self.dir.join(RECORDS_DIR)
    }

    fn record_path(&self, id: &str) -> Option<PathBuf> {
        is_valid_transfer_id(id).then(|| self.records_dir().join(format!("{id}.json")))
    }

    fn guard(&self) -> std::sync::MutexGuard<'_, ()> {
        self.lock.lock().unwrap_or_else(|err| err.into_inner())
    }

    /// 全部记录（含过期的），按 createdAt 降序。坏文件跳过。
    pub fn list(&self) -> Vec<TransferRecord> {
        let Ok(entries) = std::fs::read_dir(self.records_dir()) else {
            return Vec::new();
        };
        let mut records: Vec<TransferRecord> = entries
            .flatten()
            .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "json"))
            .filter_map(|entry| {
                let bytes = std::fs::read(entry.path()).ok()?;
                serde_json::from_slice(&bytes).ok()
            })
            .collect();
        records.sort_by(|a, b| b.created_at.cmp(&a.created_at).then(a.id.cmp(&b.id)));
        records
    }

    pub fn get(&self, id: &str) -> Option<TransferRecord> {
        let path = self.record_path(id)?;
        let bytes = std::fs::read(path).ok()?;
        serde_json::from_slice(&bytes).ok()
    }

    fn write(&self, record: &TransferRecord) -> Result<()> {
        let path = self
            .record_path(&record.id)
            .context("invalid transfer id")?;
        let json = serde_json::to_vec_pretty(record)?;
        write_atomic(&path, json)
    }

    /// 写入一条已构造好的记录（web 进程上传完成后用）。
    pub fn insert(&self, record: &TransferRecord) -> Result<()> {
        let _guard = self.guard();
        self.write(record)
    }

    /// 电脑 → 手机：校验源文件是存在的普通文件，记下 size / mtime。
    pub fn create_to_phone(&self, request: CreateToPhone) -> Result<TransferRecord, TransferError> {
        let raw = request.path.trim();
        if raw.is_empty() {
            return Err(TransferError::Invalid("path is required".into()));
        }
        let path = PathBuf::from(raw);
        if !path.is_absolute() {
            return Err(TransferError::Invalid(format!(
                "path must be absolute: {raw}"
            )));
        }
        let metadata = match std::fs::metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Err(TransferError::NotFound(raw.to_string()))
            }
            Err(error) => return Err(TransferError::Io(error.into())),
        };
        if !metadata.is_file() {
            return Err(TransferError::NotAFile(raw.to_string()));
        }
        let file_name = path
            .file_name()
            .map(|name| name.to_string_lossy().to_string())
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| "file".to_string());
        let now = now_ms();
        let record = TransferRecord {
            id: new_transfer_id(),
            direction: TransferDirection::ToPhone,
            mime_type: guess_mime(&file_name),
            file_name,
            size: metadata.len(),
            path: path.to_string_lossy().to_string(),
            note: clean_optional(request.note, 500),
            sender: TransferSender::parse(request.sender.as_deref()),
            sender_label: clean_optional(request.sender_label, 120),
            target_device_id: clean_optional(request.device_id, 128),
            source_device_id: None,
            session_id: None,
            created_at: now,
            expires_at: now + TRANSFER_TTL_MS,
            source_mtime: mtime_ms(&metadata),
            delivered_to: Vec::new(),
            pushed_at: None,
        };
        let _guard = self.guard();
        self.write(&record).map_err(TransferError::Io)?;
        Ok(record)
    }

    /// 设备下载完成后确认。记录不存在 → Ok(None)。
    pub fn ack(&self, id: &str, device_id: &str) -> Result<Option<TransferRecord>> {
        let _guard = self.guard();
        let Some(mut record) = self.get(id) else {
            return Ok(None);
        };
        if !record.delivered_to.iter().any(|d| d == device_id) {
            record.delivered_to.push(device_id.to_string());
            self.write(&record)?;
        }
        Ok(Some(record))
    }

    pub fn mark_pushed(&self, id: &str, at_ms: i64) -> Result<()> {
        let _guard = self.guard();
        let Some(mut record) = self.get(id) else {
            return Ok(());
        };
        record.pushed_at = Some(at_ms);
        self.write(&record)
    }

    /// 删除记录（不动任何用户文件）。返回是否删掉了。
    pub fn delete(&self, id: &str) -> Result<bool> {
        let Some(path) = self.record_path(id) else {
            return Ok(false);
        };
        let _guard = self.guard();
        match std::fs::remove_file(&path) {
            Ok(()) => Ok(true),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error.into()),
        }
    }

    /// 清掉过期记录（只删记录：toPhone 源文件、toComputer 上传文件都留着）。返回清了几条。
    pub fn cleanup_expired(&self, now: i64) -> usize {
        self.list()
            .into_iter()
            .filter(|record| record.is_expired_at(now))
            .filter(|record| self.delete(&record.id).unwrap_or(false))
            .count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_service(name: &str) -> (TransferService, PathBuf) {
        let root =
            std::env::temp_dir().join(format!("ccp-transfer-{name}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        (TransferService::in_data_dir(&root), root)
    }

    #[test]
    fn create_to_phone_records_file_metadata() {
        let (service, root) = temp_service("create");
        let file = root.join("report v2.pdf");
        std::fs::write(&file, b"hello").unwrap();
        let record = service
            .create_to_phone(CreateToPhone {
                path: file.to_string_lossy().to_string(),
                device_id: Some("  dev-1 ".into()),
                note: Some("  看下这个  ".into()),
                sender: Some("agent".into()),
                sender_label: Some("Claude Code · cc-pane".into()),
            })
            .unwrap();
        assert_eq!(record.file_name, "report v2.pdf");
        assert_eq!(record.size, 5);
        assert_eq!(record.mime_type, "application/pdf");
        assert_eq!(record.direction, TransferDirection::ToPhone);
        assert_eq!(record.sender, TransferSender::Agent);
        assert_eq!(record.target_device_id.as_deref(), Some("dev-1"));
        assert_eq!(record.note.as_deref(), Some("看下这个"));
        assert_eq!(record.expires_at - record.created_at, TRANSFER_TTL_MS);
        assert!(record.source_mtime.is_some());
        assert_eq!(service.get(&record.id), Some(record.clone()));
        assert_eq!(service.list(), vec![record]);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn create_to_phone_rejects_missing_dirs_and_relative() {
        let (service, root) = temp_service("reject");
        let missing = root.join("nope.txt").to_string_lossy().to_string();
        assert!(matches!(
            service.create_to_phone(CreateToPhone {
                path: missing,
                ..Default::default()
            }),
            Err(TransferError::NotFound(_))
        ));
        assert!(matches!(
            service.create_to_phone(CreateToPhone {
                path: root.to_string_lossy().to_string(),
                ..Default::default()
            }),
            Err(TransferError::NotAFile(_))
        ));
        assert!(matches!(
            service.create_to_phone(CreateToPhone {
                path: "rel/a.txt".into(),
                ..Default::default()
            }),
            Err(TransferError::Invalid(_))
        ));
        assert!(matches!(
            service.create_to_phone(CreateToPhone {
                path: "  ".into(),
                ..Default::default()
            }),
            Err(TransferError::Invalid(_))
        ));
        assert!(service.list().is_empty());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn ack_is_idempotent_and_delete_and_expiry_only_drop_records() {
        let (service, root) = temp_service("ack");
        let file = root.join("a.txt");
        std::fs::write(&file, b"x").unwrap();
        let record = service
            .create_to_phone(CreateToPhone {
                path: file.to_string_lossy().to_string(),
                ..Default::default()
            })
            .unwrap();
        service.ack(&record.id, "dev-a").unwrap();
        let acked = service.ack(&record.id, "dev-a").unwrap().unwrap();
        assert_eq!(acked.delivered_to, vec!["dev-a".to_string()]);
        assert!(service.ack("0000", "dev-a").unwrap().is_none());

        service.mark_pushed(&record.id, 42).unwrap();
        assert_eq!(service.get(&record.id).unwrap().pushed_at, Some(42));

        assert_eq!(service.cleanup_expired(record.created_at + 1), 0);
        assert_eq!(service.cleanup_expired(record.expires_at), 1);
        assert!(service.get(&record.id).is_none());
        assert!(file.exists(), "source file is never touched");
        assert!(!service.delete(&record.id).unwrap());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn ids_with_path_characters_are_rejected() {
        let (service, root) = temp_service("ids");
        assert!(is_valid_transfer_id("6f1c2d3e-aaaa-bbbb-cccc-000000000000"));
        for bad in ["", "../x", "a/b", "abc.json", "zz"] {
            assert!(!is_valid_transfer_id(bad), "{bad}");
            assert!(service.get(bad).is_none());
            assert!(!service.delete(bad).unwrap());
        }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn list_sorts_newest_first_and_skips_corrupt_files() {
        let (service, root) = temp_service("list");
        let file = root.join("a.txt");
        std::fs::write(&file, b"x").unwrap();
        let mut first = service
            .create_to_phone(CreateToPhone {
                path: file.to_string_lossy().to_string(),
                ..Default::default()
            })
            .unwrap();
        first.created_at -= 1000;
        service.insert(&first).unwrap();
        let second = service
            .create_to_phone(CreateToPhone {
                path: file.to_string_lossy().to_string(),
                ..Default::default()
            })
            .unwrap();
        std::fs::write(service.records_dir().join("broken.json"), b"{not json").unwrap();
        let ids: Vec<String> = service.list().into_iter().map(|r| r.id).collect();
        assert_eq!(ids, vec![second.id, first.id]);
        let _ = std::fs::remove_dir_all(root);
    }
}
