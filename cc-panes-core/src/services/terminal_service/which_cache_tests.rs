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
