//! 本机 PTY 在 daemon、桌面或 Web 进程内创建。统一在真正启动的一侧补写启动历史，
//! 不让 daemon 创建或迁移主库。
use super::*;
use crate::repository::{daemon_follower_window, Database, HistoryRepository};

pub(super) fn history(paths: &AppPaths) -> Option<HistoryRepository> {
    let path = paths.database_path();
    if !path.is_file() {
        return None;
    }
    match Database::open_follower(&path, daemon_follower_window()) {
        Ok(opened) => Some(HistoryRepository::new(Arc::new(opened.database))),
        Err(error) => {
            // 旧桌面尚未迁移或库不可用：这次启动不补写，不影响启动本身。
            warn!(%error, "launch history unavailable");
            None
        }
    }
}

// 桌面通常先写启动行，编排和部分恢复入口会等 create_session 返回后再写。
// 后一种情况不能在启动线程里等，且不能提前插入一条缺供应商/账号信息的占位行。
pub(super) fn after_history_insert(
    pty: &str,
    write: impl Fn() -> std::result::Result<bool, String> + Send + 'static,
) {
    match write() {
        Ok(true) => return,
        Err(error) => {
            warn!(%pty, %error, "launch history write failed");
            return;
        }
        Ok(false) => {}
    }
    let session = pty.to_owned();
    let result = std::thread::Builder::new()
        .name("launch-history".into())
        .spawn(move || {
            for delay in [50, 100, 200, 400, 800, 1600] {
                std::thread::sleep(std::time::Duration::from_millis(delay));
                match write() {
                    Ok(true) => return,
                    Ok(false) => continue,
                    Err(error) => {
                        warn!(%session, %error, "launch history retry failed");
                        return;
                    }
                }
            }
            warn!(%session, "launch history row did not arrive");
        });
    if let Err(error) = result {
        warn!(%pty, %error, "could not start launch history retry");
    }
}
