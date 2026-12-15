//! Only typed, non-executable metadata crosses a daemon generation. Both the
//! dedupe key and the title of an MCP request are free text and may be private.
use super::{fingerprint, DigestQueue, NotificationDigest, OrchestratorControl, Pending, LIMIT};
use cc_panes_core::utils::atomic_file::write_atomic;
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    io::{self, Read},
    path::{Path, PathBuf},
    sync::{Arc, Weak},
    time::Duration,
};

const FILE: &str = "offline-notices-v1.json";
const MAX_BYTES: u64 = 64 * 1024;

pub(super) struct Entry {
    pub(super) id: String,
    pub(super) digest: NotificationDigest,
    kind: Kind,
}

impl Entry {
    pub(super) fn new(digest: NotificationDigest) -> Self {
        Self {
            id: fingerprint(&digest.dedupe_key),
            kind: Kind::from_key(&digest.dedupe_key),
            digest,
        }
    }

    pub(super) fn is_approval(&self) -> bool {
        matches!(self.kind, Kind::Approval)
    }
}

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum Kind {
    Approval,
    Exit,
    Waiting,
    Turn,
    Error,
    Slow,
    Other,
}

impl Kind {
    fn from_key(key: &str) -> Self {
        match key.split_once(':').map(|(prefix, _)| prefix) {
            Some("workflow_approval") => Self::Approval,
            Some("exit") => Self::Exit,
            Some("waiting") => Self::Waiting,
            Some("turn") => Self::Turn,
            Some("error") => Self::Error,
            Some("slow") => Self::Slow,
            _ => Self::Other,
        }
    }

    fn labels(self) -> (&'static str, &'static str) {
        match self {
            Self::Approval => ("workflow_approval", "Workflow approval needed"),
            Self::Exit => ("exit", "Session exited"),
            Self::Waiting => ("waiting", "Waiting for input"),
            Self::Turn => ("turn", "Turn completed"),
            Self::Error => ("error", "Session error"),
            Self::Slow => ("slow", "Long-running tool"),
            Self::Other => ("notification", "Notification"),
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SavedEntry {
    id: String,
    kind: Kind,
    count: u32,
    last_at_ms: u64,
}

impl SavedEntry {
    fn restore(self) -> Entry {
        let (prefix, title) = self.kind.labels();
        Entry {
            digest: NotificationDigest {
                dedupe_key: format!("{prefix}:sha256:{}", self.id),
                title: title.to_owned(),
                count: self.count,
                last_at_ms: self.last_at_ms,
                body: None,
            },
            id: self.id,
            kind: self.kind,
        }
    }
}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Saved {
    items: Vec<SavedEntry>,
    delivered_approvals: Vec<String>,
}

fn valid_id(id: &str) -> bool {
    id.len() == 64
        && id
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

impl Saved {
    fn capture(pending: &Pending) -> Self {
        Self {
            items: pending
                .items
                .iter()
                .map(|entry| SavedEntry {
                    id: entry.id.clone(),
                    kind: entry.kind,
                    count: entry.digest.count,
                    last_at_ms: entry.digest.last_at_ms,
                })
                .collect(),
            delivered_approvals: pending.delivered_approvals.iter().cloned().collect(),
        }
    }

    fn read(path: &Path) -> io::Result<Self> {
        let file = match File::open(path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            other => other?,
        };
        let mut bytes = Vec::new();
        file.take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
        if let Ok(snapshot) = serde_json::from_slice::<Self>(&bytes) {
            if bytes.len() as u64 <= MAX_BYTES
                && snapshot.items.len() <= LIMIT
                && snapshot.delivered_approvals.len() <= LIMIT
                && snapshot
                    .items
                    .iter()
                    .all(|item| valid_id(&item.id) && item.count != 0)
                && snapshot.delivered_approvals.iter().all(|id| valid_id(id))
            {
                return Ok(snapshot);
            }
        }
        // Don't log arbitrary values from a damaged or foreign file.
        tracing::warn!("invalid offline notice store; ignoring snapshot");
        Ok(Self::default())
    }

    fn merge(self, pending: &mut Pending) {
        // The outgoing process may have held the file lock during our startup.
        // Restore older entries first so any locally accepted arrivals stay newer.
        let local = std::mem::take(&mut pending.items);
        let acknowledged = std::mem::take(&mut pending.delivered_approvals);
        for id in self.delivered_approvals.into_iter().chain(acknowledged) {
            pending.remember_approval(id);
        }
        for entry in self.items.into_iter().map(SavedEntry::restore).chain(local) {
            pending.merge(entry);
        }
    }
}

pub(super) struct Store {
    path: PathBuf,
    owner: Weak<OrchestratorControl>,
    lock: Option<File>,
    dirty: bool,
    retrying: bool,
    waiting_for_owner: bool,
}

impl Drop for Store {
    fn drop(&mut self) {
        if let Some(file) = &self.lock {
            let _ = file.unlock();
        }
    }
}

impl Store {
    fn sync(&mut self, pending: &mut Pending) -> anyhow::Result<()> {
        if self.lock.is_none() {
            self.waiting_for_owner = false;
            fs::create_dir_all(self.path.parent().expect("runtime path"))?;
            // Retain a stable sibling across atomic replacements. A retiring
            // daemon cannot overwrite the replacement's later acknowledgement.
            let lock = File::options()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .open(self.path.with_extension("lock"))?;
            match lock.try_lock() {
                Ok(()) => {}
                Err(std::fs::TryLockError::WouldBlock) => {
                    self.waiting_for_owner = true;
                    anyhow::bail!("another notice owner is draining");
                }
                Err(error) => anyhow::bail!("cannot lock offline notices: {error}"),
            }
            Saved::read(&self.path)?.merge(pending);
            self.lock = Some(lock);
        }
        if self.dirty {
            let bytes = serde_json::to_vec(&Saved::capture(pending))?;
            write_atomic(&self.path, bytes)?;
            self.dirty = false;
        }
        Ok(())
    }

    fn retry(&mut self) {
        if self.retrying {
            return;
        }
        tracing::warn!("offline notice store unavailable; retrying with latest queue");
        let weak = self.owner.clone();
        self.retrying = std::thread::Builder::new()
            .name("notice-store-retry".into())
            .spawn(move || {
                let mut delay = Duration::from_millis(250);
                loop {
                    std::thread::sleep(delay);
                    let Some(control) = weak.upgrade() else { break };
                    let mut pending = control.notices.0.lock();
                    if pending.sync_store() {
                        if let Some(store) = &mut pending.store {
                            store.retrying = false;
                        }
                        pending.flush(control.providers());
                        break;
                    }
                    delay = (delay * 2).min(Duration::from_secs(5));
                }
            })
            .is_ok();
    }
}

impl DigestQueue {
    pub(crate) fn enable_store(&self, control: &Arc<OrchestratorControl>, data_dir: &Path) {
        let mut pending = self.0.lock();
        if pending.store.is_some() {
            return;
        }
        let dirty = !pending.items.is_empty() || !pending.delivered_approvals.is_empty();
        pending.store = Some(Store {
            path: data_dir.join("runtime").join(FILE),
            owner: Arc::downgrade(control),
            lock: None,
            dirty,
            retrying: false,
            waiting_for_owner: false,
        });
        pending.sync_store();
    }
}

impl Pending {
    pub(super) fn awaiting_history(&self) -> bool {
        self.store
            .as_ref()
            .is_some_and(|store| store.waiting_for_owner)
    }

    pub(super) fn persist(&mut self) {
        if let Some(store) = &mut self.store {
            store.dirty = true;
            self.sync_store();
        }
    }

    fn sync_store(&mut self) -> bool {
        let Some(mut store) = self.store.take() else {
            return true;
        };
        let success = store.sync(self).is_ok();
        if !success {
            store.retry();
        }
        self.store = Some(store);
        success
    }
}
