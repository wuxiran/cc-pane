//! OpenCode：全部会话在一个 SQLite 库里，默认 `~/.local/share/opencode/opencode.db`。
use super::roots::plain;
use super::*;
use crate::services::{external_usage_session_service, opencode_session_service};

pub(super) struct OpenCodeSessions;

/// 用量读的库：`OPENCODE_DB`（相对路径挂在 `XDG_DATA_HOME/opencode` 下），再看 `XDG_DATA_HOME`。
fn usage_db(ctx: &RootContext) -> Option<PathBuf> {
    let data_home = ctx.env_dir("XDG_DATA_HOME").map(|dir| dir.join("opencode"));
    match (ctx.env_dir("OPENCODE_DB"), data_home) {
        (Some(db), _) if db.is_absolute() => Some(db),
        (Some(db), Some(data_home)) => Some(data_home.join(db)),
        (None, Some(data_home)) => Some(data_home.join("opencode.db")),
        (_, None) => None,
    }
}

impl CliSessionStore for OpenCodeSessions {
    fn id(&self) -> &'static str {
        "opencode"
    }

    fn home_roots(&self, home: &Path) -> Vec<PathBuf> {
        self.dir_roots(&home.join(".local").join("share").join("opencode"))
    }

    fn dir_roots(&self, dir: &Path) -> Vec<PathBuf> {
        vec![dir.join("opencode.db")]
    }

    /// 列表认 `OPENCODE_DATA_DIR`，用量认 `OPENCODE_DB` / `XDG_DATA_HOME`。两边各认各的变量，
    /// 哪个是 OpenCode 当前版本的真实口径没有核实过，先照原样保留。
    fn roots(&self, ctx: &RootContext, purpose: RootPurpose) -> Vec<SessionScanRoot> {
        let overridden = match purpose {
            RootPurpose::Usage => usage_db(ctx),
            _ => ctx
                .env_dir("OPENCODE_DATA_DIR")
                .map(|dir| dir.join("opencode.db")),
        };
        match overridden {
            Some(db) => plain([db]),
            None => ctx.home_roots(|home| self.home_roots(home)),
        }
    }

    fn lister(&self) -> Option<&dyn SessionLister> {
        Some(self)
    }
    fn usage_scanner(&self) -> Option<&dyn UsageScanner> {
        Some(self)
    }
}

impl SessionLister for OpenCodeSessions {
    fn list(&self, query: &SessionListQuery) -> Result<Vec<SessionListItem>, String> {
        list_items!(match (query.runtime, query.project_path) {
            (ListRuntime::Wsl { distro }, Some(path)) =>
                opencode_session_service::list_wsl_sessions(path, query.limit, distro),
            (ListRuntime::Wsl { distro }, None) =>
                opencode_session_service::list_all_wsl_sessions(query.limit, distro),
            (ListRuntime::Local, Some(path)) =>
                opencode_session_service::list_sessions(path, query.limit),
            (ListRuntime::Local, None) => opencode_session_service::list_all_sessions(query.limit),
        })
    }
}

impl UsageScanner for OpenCodeSessions {
    fn label(&self) -> &'static str {
        "opencode"
    }
    /// 根就是数据库文件本身。
    fn files(&self, root: &Path) -> Vec<PathBuf> {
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
