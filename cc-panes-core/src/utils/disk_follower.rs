//! 读路径上「按文件指纹看一眼磁盘有没有变」的节流器（docs/123 §8.4.7 风险 K4）。
//!
//! 同一份配置文件（`ssh-machines.json`、`shared-mcp.json` …）被桌面和 daemon 宿主各持有
//! 一份内存副本。daemon 当编排宿主时，桌面改了文件，daemon 的只读工具必须看到新值，所以
//! 读之前按指纹（mtime + 长度）判断要不要重读。做法与 `LaunchProfileService` 的
//! `fresh_config` 相同；这里只是把指纹与节流抽出来，供「跟随磁盘」的服务实例复用。
//! 桌面的实例不用它（行为不变）。
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime};

/// 配置文件指纹（mtime + 长度）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FileStamp {
    modified: Option<SystemTime>,
    len: u64,
}

impl FileStamp {
    fn read(path: &Path) -> Option<Self> {
        let metadata = std::fs::metadata(path).ok()?;
        Some(Self {
            modified: metadata.modified().ok(),
            len: metadata.len(),
        })
    }
}

#[derive(Debug)]
struct FollowState {
    stamp: Option<FileStamp>,
    last_check: Option<Instant>,
}

/// 跟随一个文件：[`DiskFollower::changed_since_last_look`] 在文件指纹变了（且距上次检查
/// 至少 `interval`）时返回 `true`。
#[derive(Debug)]
pub struct DiskFollower {
    path: PathBuf,
    interval: Duration,
    state: Mutex<FollowState>,
}

impl DiskFollower {
    /// 以文件此刻的指纹为起点（调用方刚从这个文件加载过）。
    pub fn new(path: PathBuf, interval: Duration) -> Self {
        let stamp = FileStamp::read(&path);
        Self {
            path,
            interval,
            state: Mutex::new(FollowState {
                stamp,
                last_check: Some(Instant::now()),
            }),
        }
    }

    /// 文件自上次看过之后变了（出现、改动或长度变化）。文件不见了不算变化：调用方保留
    /// 最后一份好配置。无论调用方随后解析成败，新指纹都会记下，坏文件不会每次都重新解析。
    pub fn changed_since_last_look(&self) -> bool {
        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        let now = Instant::now();
        let due = state
            .last_check
            .is_none_or(|last| now.duration_since(last) >= self.interval);
        if !due {
            return false;
        }
        state.last_check = Some(now);
        let Some(stamp) = FileStamp::read(&self.path) else {
            return false;
        };
        if state.stamp == Some(stamp) {
            return false;
        }
        state.stamp = Some(stamp);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_a_change_once_and_ignores_a_vanished_file() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("config.json");
        std::fs::write(&path, "a").expect("write");
        let follower = DiskFollower::new(path.clone(), Duration::ZERO);
        assert!(!follower.changed_since_last_look(), "unchanged");
        std::fs::write(&path, "abc").expect("rewrite");
        assert!(follower.changed_since_last_look(), "length changed");
        assert!(!follower.changed_since_last_look(), "reported once");
        std::fs::remove_file(&path).expect("remove");
        assert!(
            !follower.changed_since_last_look(),
            "a vanished file is not a change"
        );
    }

    #[test]
    fn checks_are_throttled() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("config.json");
        std::fs::write(&path, "a").expect("write");
        let follower = DiskFollower::new(path.clone(), Duration::from_secs(3600));
        std::fs::write(&path, "abc").expect("rewrite");
        assert!(
            !follower.changed_since_last_look(),
            "inside the interval the disk is not consulted"
        );
    }
}
