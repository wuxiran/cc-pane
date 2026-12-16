use std::collections::HashMap;
use std::path::Path;

use crate::utils::error::AppError;
use crate::utils::error_codes as EC;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostPlatform {
    Windows,
    Unix,
}

impl HostPlatform {
    pub fn current() -> Self {
        #[cfg(windows)]
        {
            Self::Windows
        }
        #[cfg(not(windows))]
        {
            Self::Unix
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LaunchRuntime {
    Local,
    Wsl,
    Ssh,
}

fn path_params(path: &str) -> HashMap<String, String> {
    HashMap::from([("path".into(), path.into())])
}

fn is_windows_absolute_path(path: &str) -> bool {
    let bytes = path.as_bytes();
    (bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'/' | b'\\'))
        || path.starts_with(r"\\")
}

fn contains_parent_component(path: &str) -> bool {
    path.split(['/', '\\']).any(|component| component == "..")
}

pub fn classify_launch_cwd_for_host(
    path: &str,
    runtime: LaunchRuntime,
    host: HostPlatform,
) -> Result<(), AppError> {
    if runtime == LaunchRuntime::Ssh {
        return Ok(());
    }
    if runtime == LaunchRuntime::Wsl && host != HostPlatform::Windows {
        return Err(AppError::coded(
            EC::WSL_UNSUPPORTED,
            "WSL launch is only supported on Windows",
        ));
    }
    if path.is_empty() {
        return Err(AppError::coded(EC::PATH_EMPTY, "Path cannot be empty"));
    }
    if contains_parent_component(path) {
        return Err(AppError::coded_with_params(
            EC::PATH_TRAVERSAL,
            format!("Path contains illegal '..' component: {path}"),
            path_params(path),
        ));
    }

    let windows_absolute = is_windows_absolute_path(path);
    let unix_absolute = path.starts_with('/');
    let platform_mismatch = match host {
        HostPlatform::Windows => unix_absolute && !windows_absolute,
        HostPlatform::Unix => windows_absolute,
    };
    if platform_mismatch {
        let host_name = match host {
            HostPlatform::Windows => "Windows",
            HostPlatform::Unix => "macOS/Linux",
        };
        return Err(AppError::coded_with_params(
            EC::PATH_PLATFORM_MISMATCH,
            format!("Path does not match the {host_name} host: {path}"),
            HashMap::from([
                ("path".into(), path.into()),
                ("platform".into(), host_name.into()),
            ]),
        ));
    }

    let absolute = match host {
        HostPlatform::Windows => windows_absolute,
        HostPlatform::Unix => unix_absolute,
    };
    if !absolute {
        return Err(AppError::coded_with_params(
            EC::PATH_NOT_ABSOLUTE,
            format!("Path must be absolute: {path}"),
            path_params(path),
        ));
    }
    Ok(())
}

fn validate_existing_directory(path: &Path) -> Result<(), AppError> {
    let display = path.to_string_lossy().to_string();
    let metadata = std::fs::metadata(path).map_err(|error| {
        let code = if error.kind() == std::io::ErrorKind::NotFound {
            EC::PATH_NOT_FOUND
        } else {
            EC::PATH_INACCESSIBLE
        };
        AppError::coded_with_params(
            code,
            format!("Cannot access launch directory {display}: {error}"),
            HashMap::from([
                ("path".into(), display.clone()),
                ("detail".into(), error.to_string()),
            ]),
        )
    })?;
    if !metadata.is_dir() {
        return Err(AppError::coded_with_params(
            EC::PATH_NOT_DIRECTORY,
            format!("Launch path is not a directory: {display}"),
            path_params(&display),
        ));
    }
    Ok(())
}

pub fn validate_launch_cwd(
    project_path: &str,
    workspace_path: Option<&str>,
    runtime: LaunchRuntime,
) -> Result<(), AppError> {
    if runtime == LaunchRuntime::Ssh {
        return Ok(());
    }
    let effective_cwd = workspace_path.unwrap_or(project_path);
    classify_launch_cwd_for_host(effective_cwd, runtime, HostPlatform::current())?;
    validate_existing_directory(Path::new(effective_cwd))
}

pub fn validate_spawn_cwd(path: &Path) -> Result<(), AppError> {
    let display = path.to_string_lossy();
    classify_launch_cwd_for_host(&display, LaunchRuntime::Local, HostPlatform::current())?;
    validate_existing_directory(path)
}

#[cfg(test)]
#[path = "host_path_tests.rs"]
mod tests;
