use super::*;

#[test]
fn quote_keeps_every_character_literal() {
    assert_eq!(posix_quote(""), "''");
    assert_eq!(posix_quote("a b$c`d"), "'a b$c`d'");
    assert_eq!(posix_quote("it's"), r"'it'\''s'");
}

#[test]
fn cd_target_expands_only_a_leading_home() {
    for home in ["", "~", "~/", " ~ "] {
        assert_eq!(posix_cd_target(home), "\"$HOME\"", "{home:?}");
    }
    assert_eq!(posix_cd_target("~/my dir"), "\"$HOME\"/'my dir'");
    assert_eq!(posix_cd_target("~/$(id)"), "\"$HOME\"/'$(id)'");
    assert_eq!(posix_cd_target("/srv/~/app"), "'/srv/~/app'");
    assert_eq!(posix_cd_target("~other/app"), "'~other/app'");
}

/// 真的交给 sh 执行：目录名带空格和单引号也要进得去。
#[cfg(unix)]
#[test]
fn cd_target_works_in_a_real_shell() {
    let home = std::env::temp_dir().join(format!("ccpanes-cd-{}", std::process::id()));
    let dir = home.join("it's a project");
    std::fs::create_dir_all(&dir).unwrap();
    let output = std::process::Command::new("sh")
        .arg("-c")
        .arg(format!(
            "cd {} && pwd -P",
            posix_cd_target("~/it's a project")
        ))
        .env("HOME", &home)
        .output()
        .unwrap();
    let expected = dir.canonicalize().unwrap();
    std::fs::remove_dir_all(&home).unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).trim(),
        expected.to_string_lossy()
    );
}
