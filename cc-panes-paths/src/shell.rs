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
#[path = "shell_tests.rs"]
mod tests;
