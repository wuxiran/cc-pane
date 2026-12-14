//! Process-local, bounded delivery receipts. A body override is not a new result.
use std::collections::HashMap;
use std::hash::Hash;
use std::time::{Duration, Instant};

pub const REPORT_CACHE_CAPACITY: usize = 4096;
pub const REPORT_CACHE_TTL: Duration = Duration::from_secs(24 * 60 * 60);

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct ReportDeliveryKey {
    pub worker_id: String,
    pub report_revision: i64,
    pub status: String,
    pub leader_session_id: String,
}

struct Receipt {
    recorded_at: Instant,
    last_used: u64,
}

pub struct BoundedReportCache<K> {
    receipts: HashMap<K, Receipt>,
    sequence: u64,
}

impl<K> Default for BoundedReportCache<K> {
    fn default() -> Self {
        Self {
            receipts: HashMap::new(),
            sequence: 0,
        }
    }
}

impl<K: Clone + Eq + Hash> BoundedReportCache<K> {
    pub fn contains(&mut self, key: &K, now: Instant) -> bool {
        self.prune(now);
        self.sequence = self.sequence.wrapping_add(1);
        if let Some(receipt) = self.receipts.get_mut(key) {
            receipt.last_used = self.sequence;
            true
        } else {
            false
        }
    }

    pub fn insert(&mut self, key: K, now: Instant) -> bool {
        if self.contains(&key, now) {
            return false;
        }
        if self.receipts.len() >= REPORT_CACHE_CAPACITY {
            let oldest = self
                .receipts
                .iter()
                .min_by_key(|(_, receipt)| receipt.last_used)
                .map(|(key, _)| key.clone());
            if let Some(oldest) = oldest {
                self.receipts.remove(&oldest);
            }
        }
        self.receipts.insert(
            key,
            Receipt {
                recorded_at: now,
                last_used: self.sequence,
            },
        );
        true
    }

    fn prune(&mut self, now: Instant) {
        self.receipts.retain(|_, receipt| {
            now.saturating_duration_since(receipt.recorded_at) < REPORT_CACHE_TTL
        });
    }
}

pub type SentReportCache = BoundedReportCache<ReportDeliveryKey>;
pub type FailedReportCache = BoundedReportCache<(String, u32)>;

#[cfg(test)]
mod tests {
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
}
