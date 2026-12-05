//! dsh 的 home 布局：CC-Panes 托管的共享 home、用户自己的 dsh 环境探测、关联状态。
//!
//! 形态（详见 docs/91 §12）：
//!
//! - **一个**托管 home：`<data>/dsh-home/`。所有工作空间的 web 窗格与 Agent Chat
//!   共用它，所以插件装一次处处可用、会话在两个入口之间互通。
//! - 用户自己的 dsh 环境（`$DSH_HOME`，否则 `~/.dsh`）**不直接当 DSH_HOME 用**：
//!   首次探测到时询问一次「是否复制进 CC-Panes」，同意后两边双向同步（`sync`），
//!   拒绝则记下来不再弹，之后可在设置里手动关联。
//! - CC-Panes 每次启动注入的东西（patch overlay、hooks.json、实例登记）一律放在
//!   `<data>/dsh-overlay/`，**两个 home 里都不落**，同步自然也带不回用户那边。

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// 托管 home 的目录名（`<data>/dsh-home`）。
pub(crate) const MANAGED_HOME_DIR: &str = "dsh-home";
/// CC-Panes 自己的启动材料目录（`<data>/dsh-overlay`）。
pub(crate) const OVERLAY_DIR: &str = "dsh-overlay";
/// 关联状态文件（`<data>/dsh-link.json`）。
const LINK_STATE_FILE: &str = "dsh-link.json";

/// 用户对「关联自己的 dsh 环境」的决定。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum DshLinkDecision {
    /// 还没问过（或探测到的 home 换了，需要重新问）。
    #[default]
    None,
    /// 已关联：两边双向同步。
    Linked,
    /// 用户拒绝过：不再弹窗，设置里仍可手动关联。
    Declined,
}

/// 落盘的关联状态。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DshLinkState {
    #[serde(default)]
    pub decision: DshLinkDecision,
    /// 决定针对的用户 home。探测结果变了（换了 `$DSH_HOME`）就视为没问过。
    #[serde(default)]
    pub user_home: Option<String>,
    #[serde(default)]
    pub decided_at: Option<String>,
    /// 旧版「每工作空间一个 home」的会话与凭据是否已并入托管 home。
    #[serde(default)]
    pub legacy_migrated: bool,
}

impl DshLinkState {
    pub(crate) fn load(data_dir: &Path) -> Self {
        std::fs::read_to_string(data_dir.join(LINK_STATE_FILE))
            .ok()
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default()
    }

    pub(crate) fn save(&self, data_dir: &Path) -> Result<(), String> {
        std::fs::create_dir_all(data_dir).map_err(|e| e.to_string())?;
        let raw = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        super::sync::write_atomic(&data_dir.join(LINK_STATE_FILE), raw.as_bytes())
    }

    /// 对某个探测到的 home 而言的有效决定：决定记的是别的 home 时一律当作没问过。
    pub fn decision_for(&self, user_home: &Path) -> DshLinkDecision {
        match &self.user_home {
            Some(recorded) if Path::new(recorded) == user_home => self.decision,
            _ => DshLinkDecision::None,
        }
    }
}

/// 一个目录算不算「用户的 dsh 环境」：至少有 dsh 自己会建的东西之一。
///
/// 空目录、只有 `.anonymous-user-id` 这类零状态的不算——没有可迁的东西，
/// 弹窗问「要不要复制」只会让人困惑。
pub fn looks_like_dsh_home(dir: &Path) -> bool {
    dir.is_dir()
        && [
            "profiles",
            "sessions",
            ".credentials.yaml",
            "skills",
            ".env",
        ]
        .iter()
        .any(|entry| dir.join(entry).exists())
}

/// 按 dsh 自己的规则解析用户 home：`$DSH_HOME`（空白视作未设）否则 `~/.dsh`。
///
/// 纯函数：环境与 OS home 由调用方传入，测试可直接构造。
pub fn resolve_user_home(env_dsh_home: Option<&str>, os_home: Option<&Path>) -> Option<PathBuf> {
    match env_dsh_home
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        Some(value) => {
            let expanded = match (value.strip_prefix("~/"), os_home) {
                (Some(rest), Some(home)) => home.join(rest),
                _ => PathBuf::from(value),
            };
            Some(expanded)
        }
        None => os_home.map(|home| home.join(".dsh")),
    }
}

/// 探测用户自己的 dsh 环境。`managed` 是托管 home——用户把 `$DSH_HOME` 指到它
/// 身上时不能把它当成「用户环境」再同步给自己。
pub fn detect_user_home(managed: &Path) -> Option<PathBuf> {
    let env = std::env::var("DSH_HOME").ok();
    let candidate = resolve_user_home(env.as_deref(), dirs::home_dir().as_deref())?;
    if !looks_like_dsh_home(&candidate) || same_dir(&candidate, managed) {
        return None;
    }
    Some(candidate)
}

fn same_dir(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn env_override_wins_and_blank_counts_as_unset() {
        let home = Path::new("/Users/me");
        assert_eq!(
            resolve_user_home(Some("/opt/dsh"), Some(home)),
            Some(PathBuf::from("/opt/dsh"))
        );
        assert_eq!(
            resolve_user_home(Some("~/x"), Some(home)),
            Some(PathBuf::from("/Users/me/x"))
        );
        assert_eq!(
            resolve_user_home(Some("   "), Some(home)),
            Some(PathBuf::from("/Users/me/.dsh"))
        );
        assert_eq!(resolve_user_home(None, None), None);
    }

    #[test]
    fn an_empty_directory_is_not_an_environment() {
        let dir = tempfile::tempdir().unwrap();
        assert!(!looks_like_dsh_home(dir.path()));
        std::fs::write(dir.path().join(".anonymous-user-id"), "x").unwrap();
        assert!(!looks_like_dsh_home(dir.path()));
        std::fs::create_dir_all(dir.path().join("profiles/web")).unwrap();
        assert!(looks_like_dsh_home(dir.path()));
    }

    #[test]
    fn a_decision_for_another_home_counts_as_not_asked() {
        let state = DshLinkState {
            decision: DshLinkDecision::Declined,
            user_home: Some("/a".into()),
            ..Default::default()
        };
        assert_eq!(
            state.decision_for(Path::new("/a")),
            DshLinkDecision::Declined
        );
        assert_eq!(state.decision_for(Path::new("/b")), DshLinkDecision::None);
    }
}
