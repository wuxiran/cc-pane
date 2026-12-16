//! 要扫描哪些目录：本机与 WSL 发行版里各 CLI 的用量目录。

use crate::models::{WslDistro, WslDistroState};
use crate::services::cli_sessions::{
    session_roots, stores, RootContext, RootPurpose, UsageScanner,
};
use std::path::PathBuf;

#[derive(Clone)]
pub(super) struct ScanRoot {
    pub(super) scanner: &'static dyn UsageScanner,
    pub(super) path: PathBuf,
    pub(super) origin: ScanOrigin,
    pub(super) twin: Option<Twin>,
}

/// 默认目录与改过位置的目录（`CODEX_HOME`）里，相对路径相同的文件是同一个会话的两份。
/// 只按默认目录里的路径记一次，内容取较长的那份（复制后可能在任一边续写）。
#[derive(Clone)]
pub(super) enum Twin {
    /// 本目录是默认目录，值为改过位置的目录。
    Relocated(PathBuf),
    /// 本目录改过位置，值为默认目录。
    Default(PathBuf),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum ScanOrigin {
    Native,
    Wsl { distro: String },
}

pub(super) fn collect_scan_roots(
    native: &RootContext,
    wsl_distros: &[WslDistro],
    wsl_vm_running: bool,
) -> Vec<ScanRoot> {
    let mut roots = Vec::new();
    push_usage_roots(native, ScanOrigin::Native, &mut roots);

    // VM 已不在跑时忽略缓存里的 Running 条目：访问 \\wsl$ 会重新唤醒 distro
    if !wsl_vm_running {
        return roots;
    }

    for distro in wsl_distros {
        let name = distro.name.trim();
        let user = distro.default_user.as_deref().map(str::trim).unwrap_or("");
        if distro.state != WslDistroState::Running || name.is_empty() || user.is_empty() {
            continue;
        }
        let home = PathBuf::from(format!(r"\\wsl$\{name}\home\{user}"));
        let origin = ScanOrigin::Wsl {
            distro: name.to_string(),
        };
        push_usage_roots(&RootContext::for_home(&home), origin, &mut roots);
    }

    roots
}

fn push_usage_roots(ctx: &RootContext, origin: ScanOrigin, roots: &mut Vec<ScanRoot>) {
    let mut push = |scanner, path: PathBuf, twin| {
        let root = ScanRoot {
            scanner,
            path,
            origin: origin.clone(),
            twin,
        };
        if !roots.iter().any(|known| known.path == root.path) {
            roots.push(root);
        }
    };
    let scanners = || stores().filter_map(|store| Some((store, store.usage_scanner()?)));
    for (store, scanner) in scanners() {
        let relocated = store.relocated_usage_root(ctx);
        let default_dir = ctx
            .home()
            .and_then(|home| store.home_roots(home).into_iter().next());
        for root in session_roots(store, ctx, RootPurpose::Usage) {
            let twin = relocated
                .clone()
                .filter(|_| Some(&root.dir) == default_dir.as_ref())
                .map(Twin::Relocated);
            push(scanner, root.dir, twin);
        }
        if let Some(dir) = relocated {
            push(scanner, dir, default_dir.map(Twin::Default));
        }
    }
    for (store, scanner) in scanners() {
        for path in ctx
            .home()
            .map(|home| store.legacy_usage_roots(home))
            .unwrap_or_default()
        {
            push(scanner, path, None);
        }
    }
}
