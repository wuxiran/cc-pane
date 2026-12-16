//! 把路径和参数拼进 POSIX shell 命令行时的引用规则（本机、WSL、SSH 远端共用）。

/// 单引号包裹，内部单引号写成 `'\''`。结果在 POSIX shell 里是一个原样的参数。
pub fn posix_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', r"'\''"))
}

/// `cd` 的目标。引号里的 `~` 不会展开，所以 `~` 和 `~/x` 改写成 `"$HOME"`，
/// 由执行命令的那台机器展开；其余原样加引号。空路径按主目录处理。
pub fn posix_cd_target(path: &str) -> String {
    let path = path.trim();
    match path.strip_prefix("~/") {
        Some("") => "\"$HOME\"".to_string(),
        Some(rest) => format!("\"$HOME\"/{}", posix_quote(rest)),
        None if path.is_empty() || path == "~" => "\"$HOME\"".to_string(),
        None => posix_quote(path),
    }
}

#[cfg(test)]
mod tests {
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
}
