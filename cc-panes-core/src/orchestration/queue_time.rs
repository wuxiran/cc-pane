//! Instant 不能跨进程。落盘保存首次入队的 UTC 毫秒，重启只还原年龄，不重置 TTL。
use serde::{Deserialize, Deserializer, Serializer};
use std::time::{Duration, Instant};

pub(super) fn serialize<S: Serializer>(at: &Instant, serializer: S) -> Result<S::Ok, S::Error> {
    let age = i64::try_from(at.elapsed().as_millis()).unwrap_or(i64::MAX);
    serializer.serialize_i64(chrono::Utc::now().timestamp_millis().saturating_sub(age))
}

pub(super) fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Instant, D::Error> {
    let timestamp = i64::deserialize(d)?;
    let age = chrono::Utc::now()
        .timestamp_millis()
        .saturating_sub(timestamp)
        .clamp(0, 86_400_000);
    Instant::now()
        .checked_sub(Duration::from_millis(age as u64))
        .ok_or_else(|| serde::de::Error::custom("invalid delivery time"))
}
