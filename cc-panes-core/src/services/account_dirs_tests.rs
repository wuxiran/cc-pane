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
