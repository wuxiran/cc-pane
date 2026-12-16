use super::*;
use crate::models::provider::login_dir_env_var;

#[test]
fn every_login_cli_has_a_layout_with_the_agreed_dir_variable() {
    for cli in ["claude", "codex", "gemini", "antigravity", "grok"] {
        let layout = layout_for(cli).unwrap_or_else(|| panic!("{cli} has no layout"));
        assert_eq!(Some(layout.dir_env_var), login_dir_env_var(cli));
        assert!(!layout.shared.is_empty());
    }
    assert_eq!(all_layouts().len(), 5);
    assert!(layout_for("kimi").is_none());
}

/// 凭据和会话历史永远不在链接白名单里，也不会被某个共享目录「顺带」包进去。
#[test]
fn credentials_and_history_are_never_shared() {
    for layout in all_layouts() {
        for isolated in layout.isolated {
            for shared in layout.shared {
                assert_ne!(shared, isolated, "{} shares {isolated}", layout.cli_tool);
                assert!(
                    !Path::new(isolated).starts_with(shared),
                    "{}: shared '{shared}' contains isolated '{isolated}'",
                    layout.cli_tool
                );
            }
        }
        for shared in layout.shared {
            let lower = shared.to_ascii_lowercase();
            for needle in ["auth", "cred", "token", "session", "history"] {
                assert!(
                    !lower.contains(needle),
                    "{}: '{shared}' looks like credentials or history",
                    layout.cli_tool
                );
            }
        }
    }
}

#[test]
fn default_dirs_follow_each_cli() {
    let home = Path::new("/home/u");
    let dir = |cli: &str| layout_for(cli).unwrap().default_dir(home, None);
    assert_eq!(dir("claude"), Path::new("/home/u/.claude"));
    assert_eq!(dir("codex"), Path::new("/home/u/.codex"));
    // GEMINI_CLI_HOME 替换的是主目录本身。
    assert_eq!(dir("gemini"), Path::new("/home/u"));
    assert_eq!(dir("antigravity"), Path::new("/home/u/.gemini"));
    assert_eq!(dir("grok"), Path::new("/home/u/.grok"));
    assert_eq!(
        layout_for("codex")
            .unwrap()
            .default_dir(home, Some(Path::new("/custom/codex"))),
        Path::new("/custom/codex")
    );
}
