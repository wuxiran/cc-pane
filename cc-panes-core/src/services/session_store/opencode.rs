//! OpenCode：会话在 SQLite 里，有用量和列表。

use super::{ListQuery, ListSource, SessionStore, StoredSession, Support, UsageSource, WslListing};
use crate::models::SessionUsageScan;
use crate::services::external_usage_session_service;
use crate::services::opencode_session_service::{self as sessions, OpenCodeSession};
use std::path::{Path, PathBuf};

/// OpenCode。
pub(super) struct OpenCodeStore;

impl SessionStore for OpenCodeStore {
    fn cli(&self) -> &'static str {
        "opencode"
    }

    fn usage(&self) -> Support<&dyn UsageSource> {
        Ok(self)
    }

    fn list(&self) -> Support<&dyn ListSource> {
        Ok(self)
    }
}

impl UsageSource for OpenCodeStore {
    fn label(&self) -> &'static str {
        "opencode"
    }

    fn roots(&self, home: &Path, use_env: bool) -> Vec<PathBuf> {
        vec![external_usage_session_service::opencode_db_path(
            home, use_env,
        )]
    }

    /// 根本身就是数据库文件。
    fn collect_files(&self, root: &Path) -> Vec<PathBuf> {
        vec![root.to_path_buf()]
    }

    fn scan(&self, path: &Path) -> Result<SessionUsageScan, String> {
        external_usage_session_service::read_opencode_session_usage(path).map(|entries| {
            SessionUsageScan {
                entries,
                ..SessionUsageScan::default()
            }
        })
    }
}

impl ListSource for OpenCodeStore {
    fn wsl(&self) -> WslListing {
        WslListing::Supported
    }

    fn list(&self, query: &ListQuery<'_>) -> Result<Vec<StoredSession>, String> {
        let items = match (query.wsl, query.project_path) {
            (true, Some(path)) => sessions::list_wsl_sessions(path, query.limit, query.wsl_distro),
            (true, None) => sessions::list_all_wsl_sessions(query.limit, query.wsl_distro),
            (false, Some(path)) => sessions::list_sessions(path, query.limit),
            (false, None) => sessions::list_all_sessions(query.limit),
        }?;
        Ok(items.into_iter().map(stored).collect())
    }
}

fn stored(session: OpenCodeSession) -> StoredSession {
    StoredSession {
        id: session.id,
        project_path: session.project_path,
        modified_at: session.modified_at,
        description: session.description,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usage_root_is_the_database_file_itself() {
        let home = Path::new("/home/u");
        let db = home.join(".local/share/opencode/opencode.db");
        assert_eq!(OpenCodeStore.label(), "opencode");
        assert_eq!(OpenCodeStore.roots(home, false), vec![db.clone()]);
        assert_eq!(OpenCodeStore.collect_files(&db), vec![db]);
    }
}
