use crate::utils::{canonical_project_path, project_identity_key};
use std::path::{Component, Path, PathBuf};

/// Extract the displayed suffix using the same canonical components as the
/// identity comparison. A case-insensitive prefix must not be stripped again
/// using a case-sensitive string operation.
pub(super) fn relative_project_path(project: &str, root: &str) -> Option<String> {
    if [project, root].iter().any(|path| {
        path.split(['/', '\\'])
            .any(|part| part == "." || part == "..")
    }) {
        // Treat a non-normalized registration as external rather than emitting
        // a suffix that could escape the destination root.
        return None;
    }
    let project_key = comparison_key(project);
    let root_key = comparison_key(root);
    if project_key == root_key {
        return Some(String::new());
    }
    if !project_key.starts_with(&(root_key + "/")) {
        return None;
    }
    let display_root = canonical_project_path(root).replace('\\', "/");
    let root_depth = display_root
        .split('/')
        .filter(|part| !part.is_empty())
        .count();
    Some(
        canonical_project_path(project)
            .replace('\\', "/")
            .split('/')
            .filter(|part| !part.is_empty())
            .skip(root_depth)
            .collect::<Vec<_>>()
            .join("/"),
    )
}

pub(super) fn comparison_key(path: &str) -> String {
    project_identity_key(path)
        .replace('\\', "/")
        .trim_end_matches('/')
        .to_string()
}

/// Resolve every existing ancestor before appending a missing suffix. Processing
/// `..` after resolving symlinks preserves the host's physical path semantics.
fn physical_path(path: &Path) -> Result<PathBuf, String> {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map_err(|e| e.to_string())?
            .join(path)
    };
    let mut resolved = PathBuf::new();
    for component in absolute.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                resolved.pop();
            }
            Component::Normal(name) => {
                resolved.push(name);
                match std::fs::symlink_metadata(&resolved) {
                    Ok(_) => resolved = resolved.canonicalize().map_err(|e| e.to_string())?,
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(error) => return Err(error.to_string()),
                }
            }
            other => resolved.push(other.as_os_str()),
        }
    }
    Ok(resolved)
}

pub(super) fn ensure_separate_target(source: &Path, target: &Path) -> Result<(), String> {
    let source = comparison_key(&physical_path(source)?.to_string_lossy());
    let target = comparison_key(&physical_path(target)?.to_string_lossy());
    if source == target {
        return Err("Migration target root cannot be the same as source root".to_string());
    }
    if target.starts_with(&(source + "/")) {
        return Err("Migration target root cannot be inside the source workspace".to_string());
    }
    Ok(())
}

#[cfg(test)]
#[path = "migration_paths_tests.rs"]
mod tests;
