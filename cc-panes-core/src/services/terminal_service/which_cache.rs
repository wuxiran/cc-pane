//! 进程级 `which` 缓存。
//!
//! 终端启动路径上反复扫 PATH 会阻塞，所以缓存结果；但 daemon 是长驻进程，
//! 「没找到」若永久缓存，用户之后装上的 ssh / pwsh / wsl 永远看不见。
//! 因此：找到的路径一直缓存；未找到只缓存 `NEGATIVE_TTL`，过期后重新扫描。

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// 「未找到」结果的缓存时长。
pub(super) const NEGATIVE_TTL: Duration = Duration::from_secs(60);

enum Entry {
    Found(PathBuf),
    Missing { checked_at: Instant },
}

#[derive(Default)]
struct WhichCache {
    entries: HashMap<String, Entry>,
}

impl WhichCache {
    fn lookup(
        &mut self,
        name: &str,
        now: Instant,
        negative_ttl: Duration,
        resolve: impl FnOnce(&str) -> Result<PathBuf, which::Error>,
    ) -> Result<PathBuf, which::Error> {
        match self.entries.get(name) {
            Some(Entry::Found(path)) => return Ok(path.clone()),
            Some(Entry::Missing { checked_at })
                if now.saturating_duration_since(*checked_at) < negative_ttl =>
            {
                return Err(which::Error::CannotFindBinaryPath);
            }
            _ => {}
        }
        let result = resolve(name);
        let entry = match &result {
            Ok(path) => Entry::Found(path.clone()),
            Err(_) => Entry::Missing { checked_at: now },
        };
        self.entries.insert(name.to_string(), entry);
        result
    }
}

/// Process-wide `which` cache so PATH scans do not repeatedly block terminal startup.
pub(super) fn cached_which(name: &str) -> Result<PathBuf, which::Error> {
    static CACHE: OnceLock<Mutex<WhichCache>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(WhichCache::default()));
    let mut cache = cache.lock().unwrap_or_else(|error| error.into_inner());
    cache.lookup(name, Instant::now(), NEGATIVE_TTL, |name| {
        which::which(name)
    })
}

#[cfg(test)]
#[path = "which_cache_tests.rs"]
mod tests;
