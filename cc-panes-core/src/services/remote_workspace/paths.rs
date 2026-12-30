//! 远端路径：Windows 与 POSIX 的词法规整，以及「不得离开工作空间根目录」的判断。

use anyhow::{bail, Result};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteRoot {
    path: String,
    windows: bool,
}

impl RemoteRoot {
    /// `path` 必须是绝对路径（`D:\x`、`D:/x` 或 `/x`）。
    pub fn new(path: &str) -> Result<Self> {
        let windows = is_drive_path(path);
        if path.chars().any(char::is_control) || !(windows || path.starts_with('/')) {
            bail!("Remote path must be absolute: {path}");
        }
        Ok(Self {
            path: normalize(path, windows)?,
            windows,
        })
    }

    pub fn as_str(&self) -> &str {
        &self.path
    }

    pub fn is_windows(&self) -> bool {
        self.windows
    }

    /// 判断是否同一目录用的形式：Windows 不分大小写。
    pub fn identity(&self) -> String {
        if self.windows {
            self.path.to_lowercase()
        } else {
            self.path.clone()
        }
    }

    pub fn name(&self) -> &str {
        self.path
            .rsplit(['/', '\\'])
            .find(|part| !part.is_empty())
            .unwrap_or("root")
            .trim_end_matches(':')
    }

    /// 相对路径按根目录解析；结果必须仍在根目录内。只做词法判断，不跟随符号链接。
    pub fn resolve(&self, path: &str) -> Result<String> {
        let path = path.trim();
        if path.chars().any(char::is_control) {
            bail!("Path contains control characters");
        }
        let absolute = if self.windows {
            is_drive_path(path) || path.starts_with(['/', '\\'])
        } else {
            path.starts_with('/')
        };
        let joined = if absolute {
            path.to_string()
        } else {
            format!("{}{}{path}", self.path, self.separator())
        };
        if self.windows && !is_drive_path(&joined) {
            bail!("Use a drive path such as C:\\dir, or a path relative to the project root");
        }
        // NTFS 备用数据流（`file.txt:stream`）不是普通文件
        if self.windows && joined[2..].contains(':') {
            bail!("Invalid Windows path: {path}");
        }
        let resolved = normalize(&joined, self.windows)?;
        if !self.contains(&resolved) {
            bail!(
                "{resolved} is outside the project root {}; use `run` for files elsewhere",
                self.path
            );
        }
        Ok(resolved)
    }

    fn separator(&self) -> char {
        if self.windows {
            '\\'
        } else {
            '/'
        }
    }

    fn contains(&self, path: &str) -> bool {
        let (root, path) = if self.windows {
            (self.path.to_lowercase(), path.to_lowercase())
        } else {
            (self.path.clone(), path.to_string())
        };
        path == root
            || path
                .strip_prefix(root.trim_end_matches(self.separator()))
                .is_some_and(|rest| rest.starts_with(self.separator()))
    }
}

/// SFTP 协议里的路径：Windows OpenSSH 用 `/D:/dir`。
pub fn sftp_path(path: &str) -> String {
    if is_drive_path(path) {
        format!("/{}", path.replace('\\', "/"))
    } else {
        path.to_string()
    }
}

fn is_drive_path(path: &str) -> bool {
    let bytes = path.as_bytes();
    bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'/' | b'\\')
}

fn normalize(path: &str, windows: bool) -> Result<String> {
    let (prefix, rest, separator) = if windows {
        (
            format!("{}:", path[..1].to_ascii_uppercase()),
            path[2..].replace('/', "\\"),
            "\\",
        )
    } else {
        (String::new(), path.to_string(), "/")
    };
    let mut parts: Vec<&str> = Vec::new();
    for part in rest.split(separator) {
        match part {
            "" | "." => {}
            ".." => {
                if parts.pop().is_none() {
                    bail!("Path escapes the filesystem root: {path}");
                }
            }
            part => parts.push(part),
        }
    }
    Ok(format!("{prefix}{separator}{}", parts.join(separator)))
}

#[cfg(test)]
#[path = "paths_tests.rs"]
mod tests;
