use super::*;

#[test]
fn ttl_covers_pending_lifetime_and_duplicate_reads_do_not_extend_it() {
    assert!(REPORT_CACHE_TTL > Duration::from_secs(30 * 60));
    let now = Instant::now();
    let mut cache = BoundedReportCache::default();
    assert!(cache.insert("receipt", now));
    assert!(cache.contains(&"receipt", now + Duration::from_secs(30 * 60)));
    assert!(cache.contains(&"receipt", now + REPORT_CACHE_TTL - Duration::from_secs(1)));
    assert!(!cache.contains(&"receipt", now + REPORT_CACHE_TTL));
    assert!(cache.insert("receipt", now + REPORT_CACHE_TTL));
}

#[test]
fn capacity_uses_lru_and_never_grows_beyond_limit() {
    let now = Instant::now();
    let mut cache = BoundedReportCache::default();
    for key in 0..REPORT_CACHE_CAPACITY {
        assert!(cache.insert(key, now));
    }
    assert!(cache.contains(&0, now));
    assert!(cache.insert(REPORT_CACHE_CAPACITY, now));
    assert_eq!(cache.receipts.len(), REPORT_CACHE_CAPACITY);
    assert!(cache.contains(&0, now));
    assert!(!cache.contains(&1, now));
    for key in REPORT_CACHE_CAPACITY..REPORT_CACHE_CAPACITY * 3 {
        cache.insert(key, now);
    }
    assert_eq!(cache.receipts.len(), REPORT_CACHE_CAPACITY);
}

/// 回执缓存的容量与寿命按字面值锁住（不经常量）：4096 条、24 小时（满 24 小时即失效）。
/// 寿命必须长于 30 分钟的补投 TTL，否则排队中的重复投递会被当成新结果。
#[test]
fn capacity_and_lifetime_match_the_contract() {
    let now = Instant::now();
    let mut cache = BoundedReportCache::default();
    for key in 0..4096usize {
        assert!(cache.insert(key, now));
    }
    assert_eq!(cache.receipts.len(), 4096);
    assert!(cache.contains(&0, now));
    assert!(cache.insert(4096, now));
    assert_eq!(cache.receipts.len(), 4096);
    assert!(
        !cache.contains(&1, now),
        "the least recently used receipt is evicted"
    );

    let mut cache = BoundedReportCache::default();
    assert!(cache.insert("receipt", now));
    assert!(cache.contains(&"receipt", now + Duration::from_secs(86_399)));
    assert!(!cache.contains(&"receipt", now + Duration::from_secs(86_400)));
}
