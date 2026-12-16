//! Freehand：本机 `$FREEHAND_HOME/sessions/*/session.json`（docs/118）。目前只有历史列表。
use super::*;
use crate::services::freehand_session_service;

pub(super) struct FreehandSessions;

impl CliSessionStore for FreehandSessions {
    fn id(&self) -> &'static str {
        "freehand"
    }
    fn lister(&self) -> Option<&dyn SessionLister> {
        Some(self)
    }
}

impl SessionLister for FreehandSessions {
    fn runtime_fields(&self) -> ListedRuntimeFields {
        ListedRuntimeFields {
            runtime_kind: true,
            wsl_distro: false,
        }
    }

    fn list(&self, query: &SessionListQuery) -> Result<Vec<SessionListItem>, String> {
        if query.runtime != ListRuntime::Local {
            return Err(
                "错误: Freehand 的 WSL 会话列表暂不支持（v1 只读本机 ~/.freehand/sessions）"
                    .to_string(),
            );
        }
        list_items!(match query.project_path {
            Some(path) => freehand_session_service::list_sessions(path, query.limit),
            None => freehand_session_service::list_all_sessions(query.limit),
        })
    }
}
