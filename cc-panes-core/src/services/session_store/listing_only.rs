//! 只支持列出历史会话的 CLI：Cursor、Freehand。

use super::{ListQuery, ListSource, SessionStore, StoredSession, Support, WslListing};
use crate::services::cursor_session_service::{self, CursorSession};
use crate::services::freehand_session_service::{self, FreehandSession};

/// Cursor Agent。
pub(super) struct CursorStore;

impl SessionStore for CursorStore {
    fn cli(&self) -> &'static str {
        "cursor"
    }

    fn list(&self) -> Support<&dyn ListSource> {
        Ok(self)
    }
}

impl ListSource for CursorStore {
    fn wsl(&self) -> WslListing {
        WslListing::Supported
    }

    fn list(&self, query: &ListQuery<'_>) -> Result<Vec<StoredSession>, String> {
        use cursor_session_service as sessions;
        let items = match (query.wsl, query.project_path) {
            (true, Some(path)) => sessions::list_wsl_sessions(path, query.limit, query.wsl_distro),
            (true, None) => sessions::list_all_wsl_sessions(query.limit, query.wsl_distro),
            (false, Some(path)) => sessions::list_sessions(path, query.limit),
            (false, None) => sessions::list_all_sessions(query.limit),
        }?;
        Ok(items.into_iter().map(stored_cursor).collect())
    }
}

fn stored_cursor(session: CursorSession) -> StoredSession {
    StoredSession {
        id: session.id,
        project_path: session.project_path,
        modified_at: session.modified_at,
        description: session.description,
    }
}

/// Freehand：本机 `$FREEHAND_HOME/sessions/*/session.json`（docs/118）；WSL 未采集。
pub(super) struct FreehandStore;

impl SessionStore for FreehandStore {
    fn cli(&self) -> &'static str {
        "freehand"
    }

    fn list(&self) -> Support<&dyn ListSource> {
        Ok(self)
    }
}

impl ListSource for FreehandStore {
    fn wsl(&self) -> WslListing {
        WslListing::Unsupported(
            "错误: Freehand 的 WSL 会话列表暂不支持（v1 只读本机 ~/.freehand/sessions）",
        )
    }

    fn list(&self, query: &ListQuery<'_>) -> Result<Vec<StoredSession>, String> {
        let items = match query.project_path {
            Some(path) => freehand_session_service::list_sessions(path, query.limit),
            None => freehand_session_service::list_all_sessions(query.limit),
        }?;
        Ok(items.into_iter().map(stored_freehand).collect())
    }
}

fn stored_freehand(session: FreehandSession) -> StoredSession {
    StoredSession {
        id: session.id,
        project_path: session.project_path,
        modified_at: session.modified_at,
        description: session.description,
    }
}

#[cfg(test)]
mod tests {
    use super::super::list_sessions;
    use super::*;

    #[test]
    fn cursor_lists_wsl_sessions() {
        assert_eq!(CursorStore.wsl(), WslListing::Supported);
    }

    #[test]
    fn freehand_rejects_wsl_with_the_agreed_message() {
        let query = ListQuery {
            project_path: None,
            limit: 1,
            wsl: true,
            wsl_distro: None,
        };
        assert_eq!(
            list_sessions("freehand", query).unwrap(),
            Err(
                "错误: Freehand 的 WSL 会话列表暂不支持（v1 只读本机 ~/.freehand/sessions）"
                    .to_string()
            )
        );
    }
}
