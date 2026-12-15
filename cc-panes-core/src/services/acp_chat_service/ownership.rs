//! The chat and its durable engine session can outlive a window. File locks
//! remain held through process teardown, and the OS releases them on a crash.
use super::{AcpLaunchSpec, AppError, AppResult};
use sha2::{Digest, Sha256};
use std::{
    fs::{File, OpenOptions},
    path::Path,
};

#[derive(Debug)]
struct Claim(File);

impl Drop for Claim {
    fn drop(&mut self) {
        // A concurrent fork can keep a duplicate descriptor until exec. Unlock
        // explicitly so a normal restart need not wait for that unrelated child.
        let _ = self.0.unlock();
    }
}

fn lock(dir: &Path, kind: &str, id: &str) -> AppResult<Claim> {
    let dir = dir.join("owners");
    std::fs::create_dir_all(&dir).map_err(|e| AppError::from(e.to_string()))?;
    let key = Sha256::digest(id.trim().as_bytes());
    let path = dir.join(format!("{kind}-{key:x}.lock"));
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let file = options
        .open(path)
        .map_err(|e| AppError::from(e.to_string()))?;
    match file.try_lock() {
        Ok(()) => Ok(Claim(file)),
        Err(std::fs::TryLockError::WouldBlock) => Err(AppError::coded(
            "ACP_CHAT_OWNED",
            "Another chat host is already running this conversation",
        )),
        Err(std::fs::TryLockError::Error(error)) => Err(AppError::from(error.to_string())),
    }
}

/// Diagnostic only. The launch path always acquires its own lock.
pub fn chat_is_owned(chats_dir: &Path, chat_id: &str) -> AppResult<bool> {
    match lock(chats_dir, "chat", chat_id) {
        Ok(_) => Ok(false),
        Err(e) if e.code() == Some("ACP_CHAT_OWNED") => Ok(true),
        Err(e) => Err(e),
    }
}

pub(super) struct Ownership {
    _chat: Claim,
    session: Option<(String, Claim)>,
}

impl Ownership {
    pub(super) fn acquire(dir: &Path, chat: &str, spec: &AcpLaunchSpec) -> AppResult<Self> {
        let mut owner = Self {
            _chat: lock(dir, "chat", chat)?,
            session: None,
        };
        if let Some(id) = spec.resume_acp_session_id.as_deref() {
            owner.bind(dir, id)?;
        }
        Ok(owner)
    }
    pub(super) fn bind(&mut self, dir: &Path, id: &str) -> AppResult<()> {
        let id = id.trim();
        if !id.is_empty()
            && self
                .session
                .as_ref()
                .is_none_or(|(current, _)| current != id)
        {
            self.session = Some((id.to_owned(), lock(dir, "session", id)?));
        }
        Ok(())
    }
}

#[test]
fn cross_host_chat_owner_releases_and_rejects_duplicate_sessions() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    let owner = lock(dir, "chat", "bot-A").unwrap();
    assert!(chat_is_owned(dir, " bot-A ").unwrap());
    assert!(!chat_is_owned(dir, "bot-B").unwrap());
    drop(owner);
    assert!(!chat_is_owned(dir, "bot-A").unwrap());
    let previous = lock(dir, "session", "resume-1").unwrap();
    assert_eq!(
        lock(dir, "session", "resume-1").unwrap_err().code(),
        Some("ACP_CHAT_OWNED")
    );
    drop(previous);
    assert!(lock(dir, "session", "resume-1").is_ok());
}
