//! 用户配置的「额外账号目录」（设置 `accountDirs.clis.<CLI id>`）。
//!
//! 有些账号切换方式只在启动 CLI 时临时改它的配置目录，本应用看不到，只能由用户告诉我们目录在哪。
//! 每条是一个配置目录，支持 `~` 和**一个**只匹配单层名字的 `*`（例：`~/accounts/*/config`）。
//! 「当前账号」指针文件的内容是账号名，拿它替换 `*` 就得到当前账号的目录。
//!
//! 规则不合法的条目在保存时拒绝；手改配置文件写进来的，解析时跳过，不影响其他条目。

use crate::models::settings::{AccountDirSettings, CliAccountDirs};
use crate::services::SettingsService;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, Weak};

/// 指针文件只该有一个账号名，读这么多足够判断。
const MAX_ACCOUNT_NAME_BYTES: usize = 128;

#[derive(Debug, Clone, PartialEq, Eq)]
struct Pattern {
    /// 没有 `*` 时是整个目录，有则是 `*` 所在层的上级。
    base: PathBuf,
    wildcard: Option<Wildcard>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Wildcard {
    before: String,
    after: String,
    /// `*` 那一层之下的部分，可为空。
    rest: PathBuf,
}

impl Pattern {
    fn parse(raw: &str, home: &Path) -> Result<Self, String> {
        let path = expand_absolute(raw, home)?;
        let mut base = PathBuf::new();
        let mut wildcard: Option<Wildcard> = None;
        for component in path.components() {
            let text = component.as_os_str().to_string_lossy();
            match (&mut wildcard, text.split_once('*')) {
                (None, None) => base.push(component),
                (Some(wildcard), None) => wildcard.rest.push(component),
                (None, Some((before, after))) if !after.contains('*') => {
                    wildcard = Some(Wildcard {
                        before: before.to_string(),
                        after: after.to_string(),
                        rest: PathBuf::new(),
                    });
                }
                _ => return Err(format!("only one single-level \"*\" is allowed: {raw}")),
            }
        }
        if wildcard.is_none() && too_broad(&base, home) {
            return Err(format!(
                "the home directory and its parents are not allowed: {raw}"
            ));
        }
        Ok(Self { base, wildcard })
    }

    /// 现在存在的目录，按名字排序。只列 `*` 所在的那一层。
    fn existing(&self, home: &Path) -> Vec<PathBuf> {
        let mut dirs: Vec<PathBuf> = match &self.wildcard {
            None => vec![self.base.clone()],
            Some(wildcard) => std::fs::read_dir(&self.base)
                .into_iter()
                .flatten()
                .flatten()
                .filter(|entry| {
                    entry
                        .file_name()
                        .to_str()
                        .is_some_and(|name| wildcard.matches(name))
                })
                .map(|entry| wildcard.below(entry.path()))
                .collect(),
        };
        // 通配和软链可能正好落到主目录（如 `/Users/*`），解析后再挡一次。
        dirs.retain(|dir| dir.is_dir() && !too_broad(dir, home));
        dirs.sort();
        dirs
    }

    /// 用账号名替换 `*`；没有 `*` 的条目不区分账号。
    fn for_account(&self, account: &str, home: &Path) -> Option<PathBuf> {
        let wildcard = self.wildcard.as_ref()?;
        let name = format!("{}{account}{}", wildcard.before, wildcard.after);
        let dir = wildcard.below(self.base.join(name));
        (dir.is_dir() && !too_broad(&dir, home)).then_some(dir)
    }
}

impl Wildcard {
    /// 与 shell 一致：`*` 打头时不匹配隐藏目录。
    fn matches(&self, name: &str) -> bool {
        name.len() > self.before.len() + self.after.len()
            && name.starts_with(&self.before)
            && name.ends_with(&self.after)
            && !(self.before.is_empty() && name.starts_with('.'))
    }

    fn below(&self, dir: PathBuf) -> PathBuf {
        if self.rest.as_os_str().is_empty() {
            dir
        } else {
            dir.join(&self.rest)
        }
    }
}

fn expand_absolute(raw: &str, home: &Path) -> Result<PathBuf, String> {
    let raw = raw.trim();
    let path = match raw.strip_prefix('~') {
        Some("") => home.to_path_buf(),
        Some(rest) if rest.starts_with(['/', '\\']) => {
            home.join(rest.trim_start_matches(['/', '\\']))
        }
        _ => PathBuf::from(raw),
    };
    if !path.is_absolute() {
        return Err(format!("the path must be absolute or start with ~/: {raw}"));
    }
    if path.components().any(|part| part == Component::ParentDir) {
        return Err(format!("\"..\" is not allowed: {raw}"));
    }
    Ok(path)
}

/// 根目录、主目录及其上级：当成配置目录会把无关的大目录扫进来。
fn too_broad(dir: &Path, home: &Path) -> bool {
    let contains_home = |dir: &Path, home: &Path| dir.parent().is_none() || home.starts_with(dir);
    contains_home(dir, home)
        || matches!(
            (dir.canonicalize(), home.canonicalize()),
            (Ok(dir), Ok(home)) if contains_home(&dir, &home)
        )
}

fn expand_pointer(raw: &str, home: &Path) -> Result<PathBuf, String> {
    let path = expand_absolute(raw, home)?;
    if raw.contains('*') {
        return Err(format!(
            "the current account file cannot contain \"*\": {raw}"
        ));
    }
    Ok(path)
}

/// 保存前检查。只看写法，目录不存在不算错。
pub fn validate(settings: &AccountDirSettings, home: &Path) -> Result<(), String> {
    for (cli, config) in &settings.clis {
        let in_cli = |error| format!("account directories ({cli}): {error}");
        for dir in &config.dirs {
            Pattern::parse(dir, home).map_err(in_cli)?;
        }
        if let Some(file) = config.current_account_file.as_deref() {
            expand_pointer(file, home).map_err(in_cli)?;
        }
    }
    Ok(())
}

fn patterns(config: &CliAccountDirs, home: &Path) -> Vec<Pattern> {
    config
        .dirs
        .iter()
        .filter_map(|raw| match Pattern::parse(raw, home) {
            Ok(pattern) => Some(pattern),
            Err(error) => {
                tracing::debug!(%error, "Skipped an invalid account directory");
                None
            }
        })
        .collect()
}

/// 某个 CLI 现在存在的额外账号目录，按配置顺序；可能重复，由使用方去重。
pub fn existing_dirs(settings: &AccountDirSettings, cli_tool: &str, home: &Path) -> Vec<PathBuf> {
    settings.clis.get(cli_tool).map_or_else(Vec::new, |config| {
        patterns(config, home)
            .iter()
            .flat_map(|pattern| pattern.existing(home))
            .collect()
    })
}

/// 指针文件指向的账号：（账号名，配置目录）。没配置、内容不合法或目录不存在都是 `None`。
pub fn current_account(
    settings: &AccountDirSettings,
    cli_tool: &str,
    home: &Path,
) -> Option<(String, PathBuf)> {
    let config = settings.clis.get(cli_tool)?;
    let pointer = expand_pointer(config.current_account_file.as_deref()?, home).ok()?;
    let mut content = String::new();
    std::fs::File::open(pointer)
        .ok()?
        .take(MAX_ACCOUNT_NAME_BYTES as u64 * 2)
        .read_to_string(&mut content)
        .ok()?;
    let account = content.trim();
    if !is_account_name(account) {
        return None;
    }
    patterns(config, home)
        .iter()
        .find_map(|pattern| pattern.for_account(account, home))
        .map(|dir| (account.to_string(), dir))
}

/// 账号名会拼进路径：只能是单层名字，不能带分隔符、`..`，也不能是隐藏目录。
fn is_account_name(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_ACCOUNT_NAME_BYTES
        && !value.starts_with('.')
        && !value.contains("..")
        && value
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '.' | '@' | '+'))
}

fn source() -> &'static Mutex<Option<Weak<SettingsService>>> {
    static SOURCE: OnceLock<Mutex<Option<Weak<SettingsService>>>> = OnceLock::new();
    SOURCE.get_or_init(|| Mutex::new(None))
}

/// 给没有 `SettingsService` 的会话读取函数用，应用启动时调用一次。没注册就等于没配置。
pub fn register_settings_source(settings: &Arc<SettingsService>) {
    if let Some(home) = dirs::home_dir() {
        if let Err(error) = validate(&settings.get_settings().account_dirs, &home) {
            tracing::warn!(%error, "Invalid entries in account directory settings are ignored");
        }
    }
    *source().lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::downgrade(settings));
}

pub(crate) fn registered_settings() -> AccountDirSettings {
    let settings = source()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .and_then(Weak::upgrade);
    settings
        .map(|settings| settings.get_settings().account_dirs)
        .unwrap_or_default()
}

/// 测试夹具：只给 Claude 配一组目录。
#[cfg(test)]
pub(crate) fn claude_settings(dirs: &[&str], pointer: Option<&str>) -> AccountDirSettings {
    AccountDirSettings {
        clis: [(
            "claude".to_string(),
            CliAccountDirs {
                dirs: dirs.iter().map(|dir| dir.to_string()).collect(),
                current_account_file: pointer.map(str::to_string),
            },
        )]
        .into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn home_with(dirs: &[&str]) -> (tempfile::TempDir, PathBuf) {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        fs::create_dir_all(&home).unwrap();
        for dir in dirs {
            fs::create_dir_all(home.join(dir)).unwrap();
        }
        (temp, home)
    }

    fn found(home: &Path, dirs: &[&str]) -> Vec<String> {
        existing_dirs(&claude_settings(dirs, None), "claude", home)
            .iter()
            .map(|dir| {
                let dir = dir.strip_prefix(home).unwrap();
                dir.to_string_lossy().replace('\\', "/")
            })
            .collect()
    }

    #[test]
    fn wildcard_lists_one_level_and_skips_what_is_missing() {
        let (_temp, home) = home_with(&[
            "accounts/b/config",
            "accounts/a/config",
            "accounts/.hidden/config",
            "accounts/empty",
            "accounts/a/deep/config",
            "named/team-1",
            "named/other",
            "single",
        ]);
        fs::write(home.join("accounts/file"), "x").unwrap();
        assert_eq!(
            found(&home, &["~/accounts/*/config", "~/gone", "~/gone/*/x"]),
            ["accounts/a/config", "accounts/b/config"]
        );
        assert_eq!(
            found(&home, &["~/named/team-*", "~/single"]),
            ["named/team-1", "single"]
        );
        let absolute = home.join("single").to_string_lossy().into_owned();
        assert_eq!(found(&home, &[&absolute]), ["single"]);
        let settings = claude_settings(&["~/single"], None);
        assert!(existing_dirs(&settings, "codex", &home).is_empty());
    }

    #[test]
    fn unsafe_patterns_are_rejected_and_never_resolved() {
        let (_temp, home) = home_with(&["accounts/a/config"]);
        let home_text = home.to_string_lossy().into_owned();
        let parent = home.parent().unwrap().to_string_lossy().into_owned();
        let root = home
            .ancestors()
            .last()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        for bad in [
            "",
            "  ",
            "accounts/*",
            "./a",
            "~other/x",
            "~",
            "~/",
            "~/.",
            "/",
            "~/**",
            "~/**/config",
            "~/*/*/config",
            "~/a*b*",
            "~/accounts/../..",
            &home_text,
            &parent,
            &root,
        ] {
            let settings = claude_settings(&[bad], None);
            assert!(validate(&settings, &home).is_err(), "{bad:?}");
            assert!(
                existing_dirs(&settings, "claude", &home).is_empty(),
                "{bad:?}"
            );
        }
        let settings = claude_settings(&["~/accounts/*/config", "~/not-there-yet"], Some("~/now"));
        assert_eq!(validate(&settings, &home), Ok(()));
        for bad in ["now", "~/*/now", "~/../now"] {
            assert!(
                validate(&claude_settings(&[], Some(bad)), &home).is_err(),
                "{bad:?}"
            );
        }
    }

    /// 通配碰巧匹配到主目录，或软链指回主目录，都不能当成账号目录。
    #[test]
    fn matches_that_are_the_home_directory_are_dropped() {
        let (temp, home) = home_with(&[]);
        fs::create_dir_all(temp.path().join("other")).unwrap();
        let pattern = format!("{}/*", temp.path().display());
        let settings = claude_settings(&[&pattern], None);
        assert_eq!(
            existing_dirs(&settings, "claude", &home),
            [temp.path().join("other")]
        );
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&home, home.join("loop")).unwrap();
            assert!(found(&home, &["~/loop"]).is_empty());
        }
    }

    #[test]
    fn pointer_content_fills_the_wildcard() {
        let (_temp, home) = home_with(&["single", "accounts/a/config", "accounts/me@x.org/config"]);
        let settings = claude_settings(&["~/single", "~/accounts/*/config"], Some("~/now"));
        let current = || current_account(&settings, "claude", &home);
        assert_eq!(current(), None, "指针文件不存在");
        for (content, account) in [("a\n", "a"), (" me@x.org ", "me@x.org")] {
            fs::write(home.join("now"), content).unwrap();
            let dir = home.join("accounts").join(account).join("config");
            assert_eq!(current(), Some((account.to_string(), dir)));
        }
        let long = "a".repeat(5_000);
        for bad in [
            "", "gone", "..", "a/../a", "a/b", "a\\b", ".a", "a..b", "a\nb", "*", &long,
        ] {
            fs::write(home.join("now"), bad).unwrap();
            assert_eq!(current(), None, "{bad:?}");
        }
        fs::write(home.join("now"), "a").unwrap();
        for incomplete in [
            claude_settings(&["~/accounts/*/config"], None),
            claude_settings(&["~/single"], Some("~/now")),
            claude_settings(&[], Some("~/now")),
            AccountDirSettings::default(),
        ] {
            assert_eq!(current_account(&incomplete, "claude", &home), None);
        }
    }
}
