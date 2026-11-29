use cc_panes_lib::models::ProjectMigrationRequest;
use cc_panes_lib::services::WorkspaceService;
use std::fs;
use std::path::{Path, PathBuf};

fn create_dir(path: &Path) {
    fs::create_dir_all(path).expect("failed to create directory");
}

fn write_file(path: &Path, content: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("failed to create parent directory");
    }
    fs::write(path, content).expect("failed to write file");
}

fn setup() -> (
    tempfile::TempDir,
    WorkspaceService,
    PathBuf,
    PathBuf,
    PathBuf,
) {
    let temp = tempfile::tempdir().expect("failed to create tempdir");
    let workspaces_dir = temp.path().join("workspaces");
    let workspace_root = temp.path().join("workspace-root");
    let external_root = temp.path().join("outside-lib");
    let target_root = temp.path().join("migrated-root");

    create_dir(&workspace_root.join("app/src"));
    create_dir(&workspace_root.join("app/.git"));
    create_dir(&workspace_root.join("app/node_modules/pkg"));
    create_dir(&workspace_root.join(".ccpanes"));
    create_dir(&external_root.join("src"));

    write_file(&workspace_root.join("CLAUDE.md"), "# Workspace");
    write_file(
        &workspace_root.join("app/src/index.ts"),
        "console.log('app');",
    );
    write_file(
        &workspace_root.join("app/.git/HEAD"),
        "ref: refs/heads/main\n",
    );
    write_file(
        &workspace_root.join("app/node_modules/pkg/skip.txt"),
        "ignored",
    );
    write_file(
        &workspace_root.join(".ccpanes/projects.csv"),
        "path,alias,branch,status\n",
    );
    write_file(
        &external_root.join("src/lib.ts"),
        "export const lib = true;\n",
    );

    let service = WorkspaceService::new(workspaces_dir);
    let workspace = service
        .create_workspace(
            "migration-test",
            Some(workspace_root.to_string_lossy().as_ref()),
        )
        .expect("failed to create workspace");
    service
        .add_project(
            &workspace.name,
            workspace_root.join("app").to_string_lossy().as_ref(),
        )
        .expect("failed to add internal project");
    service
        .add_project(&workspace.name, external_root.to_string_lossy().as_ref())
        .expect("failed to add external project");

    (temp, service, workspace_root, external_root, target_root)
}

fn get_project_id_by_path(
    service: &WorkspaceService,
    workspace_name: &str,
    project_path: &Path,
) -> String {
    service
        .get_workspace(workspace_name)
        .expect("workspace should exist")
        .projects
        .into_iter()
        .find(|project| project.path == project_path.to_string_lossy())
        .map(|project| project.id)
        .expect("project should exist")
}

#[test]
fn preview_project_migration_rejects_non_empty_target() {
    let (_temp, service, workspace_root, _external_root, target_root) = setup();
    let project_id =
        get_project_id_by_path(&service, "migration-test", &workspace_root.join("app"));
    create_dir(&target_root);
    write_file(&target_root.join("existing.txt"), "occupied");

    let error = service
        .preview_project_migration(&ProjectMigrationRequest {
            workspace_name: "migration-test".into(),
            project_id,
            target_kind: cc_panes_lib::models::WorkspaceMigrationTargetKind::Local,
            target_root: target_root.to_string_lossy().to_string(),
            target_distro: None,
        })
        .expect_err("project migration preview should reject non-empty target");

    assert!(error.contains("must be empty"));
}
