use super::*;
use crate::models::WorkspaceProject;

fn project(id: &str, path: &str) -> WorkspaceProject {
    WorkspaceProject {
        id: id.to_string(),
        path: path.to_string(),
        alias: None,
        launch_profile_id: None,
        wsl_remote_path: None,
        ssh: None,
        archived_at: None,
    }
}

#[test]
fn existing_directory_is_present() {
    let dir = std::env::temp_dir();
    assert_eq!(
        classify_path(dir.to_string_lossy().as_ref(), false),
        PathStatusKind::Present
    );
}

#[cfg(unix)]
#[test]
fn mounted_drive_path_uses_host_usable_probe_when_available() {
    let candidate = Path::new("/mnt/d");
    if !candidate.is_dir() {
        eprintln!("/mnt/d unavailable, skipping mounted-drive regression");
        return;
    }

    assert_eq!(classify_path("/mnt/d", false), PathStatusKind::Present);
}

#[test]
fn missing_directory_is_missing() {
    let dir = std::env::temp_dir().join("cc-panes-health-does-not-exist-9e1f");
    assert_eq!(
        classify_path(dir.to_string_lossy().as_ref(), false),
        PathStatusKind::Missing
    );
}

#[test]
fn ssh_project_is_unverifiable() {
    assert_eq!(
        classify_path("/home/dev/repo", true),
        PathStatusKind::Unverifiable
    );
}

#[test]
fn empty_path_is_missing() {
    assert_eq!(classify_path("   ", false), PathStatusKind::Missing);
}

// 核心回归：/mnt/<drive> 与 WSL UNC 挂载形式必须先规范化再探测，否则合法路径被误判。
#[cfg(windows)]
#[test]
fn mounted_drive_forms_resolve_to_windows_path() {
    let temp = std::env::temp_dir().join("cc-panes-health-mount-probe");
    std::fs::create_dir_all(&temp).unwrap();
    let windows_path = temp.to_string_lossy().replace('/', "\\");
    assert_eq!(
        classify_path(&windows_path, false),
        PathStatusKind::Present,
        "windows form must be present"
    );

    let drive = windows_path.chars().next().unwrap().to_ascii_lowercase();
    let tail = windows_path[2..].replace('\\', "/");
    let mnt_form = format!("/mnt/{drive}{tail}");
    assert_eq!(
        classify_path(&mnt_form, false),
        PathStatusKind::Present,
        "/mnt form must normalize back to the same directory"
    );

    let unc_form = format!(
        "\\\\wsl.localhost\\Ubuntu\\mnt\\{drive}{}",
        &windows_path[2..]
    );
    assert_eq!(
        classify_path(&unc_form, false),
        PathStatusKind::Present,
        "WSL UNC mount form must normalize back to the same directory"
    );

    std::fs::remove_dir_all(&temp).ok();
}

// 发行版未运行时，原生 Linux 路径不可判定——绝不能标成 Missing 诱导用户清理。
#[test]
fn wsl_native_path_is_unverifiable_when_vm_down() {
    assert_eq!(
        classify_path("\\\\wsl.localhost\\Ubuntu\\home\\dev\\repo", false),
        PathStatusKind::Unverifiable
    );
}

#[test]
fn check_project_paths_preserves_order_and_ids() {
    let missing = std::env::temp_dir().join("cc-panes-health-absent-4a2c");
    let projects = vec![
        project("a", std::env::temp_dir().to_string_lossy().as_ref()),
        project("b", missing.to_string_lossy().as_ref()),
    ];
    let statuses = check_project_paths(&projects);
    assert_eq!(statuses.len(), 2);
    assert_eq!(statuses[0].project_id, "a");
    assert_eq!(statuses[0].status, PathStatusKind::Present);
    assert_eq!(statuses[1].project_id, "b");
    assert_eq!(statuses[1].status, PathStatusKind::Missing);
}

#[test]
fn empty_workspace_yields_empty_statuses() {
    assert!(check_project_paths(&[]).is_empty());
}
