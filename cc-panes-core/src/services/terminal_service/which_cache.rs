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
mod tests {
    use super::*;
    use std::cell::Cell;

    fn missing(_: &str) -> Result<PathBuf, which::Error> {
        Err(which::Error::CannotFindBinaryPath)
    }

    #[test]
    fn positive_results_are_cached_forever() {
        let mut cache = WhichCache::default();
        let calls = Cell::new(0);
        let resolve = |_: &str| {
            calls.set(calls.get() + 1);
            Ok(PathBuf::from("/usr/bin/ssh"))
        };
        let start = Instant::now();
        assert_eq!(
            cache.lookup("ssh", start, NEGATIVE_TTL, resolve).unwrap(),
            PathBuf::from("/usr/bin/ssh")
        );
        let later = start + Duration::from_secs(3600);
        let again = cache
            .lookup("ssh", later, NEGATIVE_TTL, |_| panic!("should hit cache"))
            .unwrap();
        assert_eq!(again, PathBuf::from("/usr/bin/ssh"));
        assert_eq!(calls.get(), 1);
    }

    #[test]
    fn negative_results_are_cached_within_ttl() {
        let mut cache = WhichCache::default();
        let start = Instant::now();
        assert!(cache.lookup("pwsh", start, NEGATIVE_TTL, missing).is_err());
        let within = start + NEGATIVE_TTL - Duration::from_secs(1);
        assert!(cache
            .lookup("pwsh", within, NEGATIVE_TTL, |_| panic!("should hit cache"))
            .is_err());
    }

    #[test]
    fn negative_results_expire_so_new_installs_are_found() {
        let mut cache = WhichCache::default();
        let start = Instant::now();
        assert!(cache.lookup("wsl", start, NEGATIVE_TTL, missing).is_err());

        let after = start + NEGATIVE_TTL;
        let found = cache
            .lookup("wsl", after, NEGATIVE_TTL, |_| {
                Ok(PathBuf::from("/bin/wsl"))
            })
            .unwrap();
        assert_eq!(found, PathBuf::from("/bin/wsl"));
        // 之后转为永久缓存的正结果。
        let much_later = after + Duration::from_secs(86_400);
        assert!(cache
            .lookup("wsl", much_later, NEGATIVE_TTL, |_| panic!("cached"))
            .is_ok());
    }

    #[test]
    fn entries_are_keyed_by_name() {
        let mut cache = WhichCache::default();
        let now = Instant::now();
        assert!(cache.lookup("ssh", now, NEGATIVE_TTL, missing).is_err());
        assert!(cache
            .lookup("pwsh", now, NEGATIVE_TTL, |_| Ok(PathBuf::from("/p")))
            .is_ok());
    }
}
