//! 会话转录目录的自动发现：不猜具体工具（reclaude、自定义 `CLAUDE_CONFIG_DIR`、账号切换器……），
//! 而是从 hook 上报的 `transcript_path` 反推它所在的根目录并记下来，之后的扫描一并覆盖。

use super::session_index_roots::ScanRoot;
use super::session_store::stores;
use std::fs;
use std::path::{Path, PathBuf};

/// 从一条转录文件路径反推它属于哪个 CLI、扫描根在哪。
pub(super) fn transcript_root(path: &Path) -> Option<(&'static str, PathBuf)> {
    stores().find_map(|store| {
        let root = store.index().ok()?.root_of_transcript(path)?;
        Some((store.cli(), root))
    })
}

/// 把学到的根与当前进程环境变量指定的根并进扫描列表（按路径去重）。
pub(super) fn merge_extra_roots(roots: &mut Vec<ScanRoot>, learned: Vec<(String, String)>) {
    let learned = learned.into_iter().filter_map(|(cli, path)| {
        let path = PathBuf::from(path);
        Some((extra_root_cli(&cli, &path)?, path))
    });
    let from_env =
        stores().filter_map(|store| Some((store.cli(), store.index().ok()?.env_root()?)));
    for (cli_tool, path) in learned.chain(from_env) {
        if roots.iter().any(|root| same_dir(&root.path, &path)) || !path.is_dir() {
            continue;
        }
        roots.push(ScanRoot {
            cli_tool,
            path,
            source: "local",
            wsl_distro: None,
            wsl_default_distro: false,
        });
    }
}

/// 接受额外根的 CLI 返回它的注册名。`account_root` 对任意目录返回 `Some` 即表示接受；
/// 传入的 `path` 已经是转录根，所以只看有没有，不用它的返回值。
fn extra_root_cli(cli: &str, path: &Path) -> Option<&'static str> {
    let store = stores().find(|store| store.cli() == cli)?;
    store.index().ok()?.account_root(path)?;
    Some(store.cli())
}

fn same_dir(a: &Path, b: &Path) -> bool {
    a == b
        || matches!(
            (fs::canonicalize(a), fs::canonicalize(b)),
            (Ok(x), Ok(y)) if x == y
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claude_root_is_the_projects_dir() {
        let (cli, root) = transcript_root(Path::new(
            "/u/.rec/claude/accounts/1/config/projects/-Users-x-repo/abc.jsonl",
        ))
        .unwrap();
        assert_eq!(cli, "claude");
        assert_eq!(root, Path::new("/u/.rec/claude/accounts/1/config/projects"));
    }

    #[test]
    fn codex_root_is_the_sessions_dir() {
        let (cli, root) = transcript_root(Path::new(
            "/u/.codex/sessions/2026/11/20/rollout-2026-11-20T01-02-03-abc.jsonl",
        ))
        .unwrap();
        assert_eq!(cli, "codex");
        assert_eq!(root, Path::new("/u/.codex/sessions"));
    }

    #[test]
    fn unrelated_paths_are_ignored() {
        assert!(transcript_root(Path::new("/tmp/a/b/c.jsonl")).is_none());
        assert!(transcript_root(Path::new("/u/projects/x/abc.json")).is_none());
    }
}
