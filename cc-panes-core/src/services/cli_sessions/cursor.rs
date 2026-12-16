//! Cursor Agent CLI：目前只有历史列表（目录规则在读取器里，只有它一个使用方）。
use super::*;
use crate::services::cursor_session_service;

pub(super) struct CursorSessions;

impl CliSessionStore for CursorSessions {
    fn id(&self) -> &'static str {
        "cursor"
    }
    fn lister(&self) -> Option<&dyn SessionLister> {
        Some(self)
    }
}

impl SessionLister for CursorSessions {
    fn list(&self, query: &SessionListQuery) -> Result<Vec<SessionListItem>, String> {
        list_items!(match (query.runtime, query.project_path) {
            (ListRuntime::Wsl { distro }, Some(path)) =>
                cursor_session_service::list_wsl_sessions(path, query.limit, distro),
            (ListRuntime::Wsl { distro }, None) =>
                cursor_session_service::list_all_wsl_sessions(query.limit, distro),
            (ListRuntime::Local, Some(path)) =>
                cursor_session_service::list_sessions(path, query.limit),
            (ListRuntime::Local, None) => cursor_session_service::list_all_sessions(query.limit),
        })
    }
}
