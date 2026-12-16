use super::{path_is_within, project_add_error, workspaces_reference_path};
use crate::models::{Workspace, WorkspaceProject};
use std::path::Path;

fn workspace(name: &str, paths: &[&str]) -> Workspace {
    let mut workspace = Workspace::new(name.to_string(), None);
    workspace.projects = paths
        .iter()
        .enumerate()
        .map(|(index, path)| WorkspaceProject {
            id: format!("p-{index}"),
            path: (*path).to_string(),
            alias: None,
            launch_profile_id: None,
            wsl_remote_path: None,
            ssh: None,
            archived_at: None,
        })
        .collect();
    workspace
}

#[test]
fn workspace_reference_check_uses_shared_path_equivalence() {
    let workspaces = vec![
        workspace("a", &["D:/Code/App"]),
        workspace("b", &["/tmp/b"]),
    ];

    assert!(workspaces_reference_path(&workspaces, r"d:\code\app\"));
    assert!(!workspaces_reference_path(&workspaces, r"D:\Code\Other"));
}

#[test]
fn duplicate_project_error_keeps_translatable_code_and_path() {
    let error = project_add_error(
        "PROJECT_ALREADY_EXISTS: duplicate".to_string(),
        "/mnt/d/repos/app",
    );
    assert_eq!(error.code(), Some("PROJECT_ALREADY_EXISTS"));
    assert_eq!(
        error
            .params()
            .and_then(|params| params.get("path"))
            .map(String::as_str),
        Some("/mnt/d/repos/app")
    );
}

#[test]
fn path_prefix_check_is_component_aware() {
    assert!(path_is_within(
        Path::new("/data/workspaces/old/project"),
        Path::new("/data/workspaces/old")
    ));
    assert!(path_is_within(
        Path::new("/data/workspaces/old"),
        Path::new("/data/workspaces/old")
    ));
    assert!(!path_is_within(
        Path::new("/data/workspaces/old-copy/project"),
        Path::new("/data/workspaces/old")
    ));
}
