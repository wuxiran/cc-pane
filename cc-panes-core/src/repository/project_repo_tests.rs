use super::*;
use crate::models::Project;
use crate::repository::Database;

fn setup() -> ProjectRepository {
    let db = Arc::new(Database::new_in_memory().expect("创建内存数据库失败"));
    ProjectRepository::new(db)
}

fn make_project(path: &str) -> Project {
    Project {
        id: uuid::Uuid::new_v4().to_string(),
        name: path.split('/').next_back().unwrap_or("test").to_string(),
        path: path.to_string(),
        created_at: chrono::Utc::now().to_rfc3339(),
        alias: None,
    }
}

#[test]
fn test_insert_and_list() {
    let repo = setup();
    let p1 = make_project("/tmp/project-a");
    let p2 = make_project("/tmp/project-b");

    repo.insert(&p1).unwrap();
    repo.insert(&p2).unwrap();

    let projects = repo.list().unwrap();
    assert_eq!(projects.len(), 2);
}

#[test]
fn test_insert_duplicate_path_fails() {
    let repo = setup();
    let p1 = make_project("/tmp/same-path");
    let mut p2 = make_project("/tmp/same-path");
    p2.id = uuid::Uuid::new_v4().to_string();

    repo.insert(&p1).unwrap();
    let result = repo.insert(&p2);

    assert!(result.is_err());
    assert!(result.unwrap_err().contains("Project already exists"));
}

#[test]
fn test_get_existing() {
    let repo = setup();
    let project = make_project("/tmp/get-test");
    repo.insert(&project).unwrap();

    let found = repo.get(&project.id).unwrap();

    assert!(found.is_some());
    let found = found.unwrap();
    assert_eq!(found.id, project.id);
    assert_eq!(found.name, project.name);
    assert_eq!(found.path, project.path);
}

#[test]
fn test_get_non_existing() {
    let repo = setup();

    let found = repo.get("non-existent-id").unwrap();

    assert!(found.is_none());
}

#[test]
fn test_delete() {
    let repo = setup();
    let project = make_project("/tmp/delete-test");
    repo.insert(&project).unwrap();

    let deleted = repo.delete(&project.id).unwrap();
    assert!(deleted);

    let found = repo.get(&project.id).unwrap();
    assert!(found.is_none());
}

#[test]
fn test_delete_non_existing() {
    let repo = setup();

    let deleted = repo.delete("non-existent-id").unwrap();

    assert!(!deleted);
}

#[test]
fn test_update_name() {
    let repo = setup();
    let project = make_project("/tmp/rename-test");
    repo.insert(&project).unwrap();

    let updated = repo.update_name(&project.id, "新名称").unwrap();
    assert!(updated);

    let found = repo.get(&project.id).unwrap().unwrap();
    assert_eq!(found.name, "新名称");
}

#[test]
fn test_exists_by_path() {
    let repo = setup();
    let project = make_project("/tmp/exists-test");
    repo.insert(&project).unwrap();

    assert!(repo.exists_by_path("/tmp/exists-test").unwrap());
    assert!(!repo.exists_by_path("/tmp/not-exists").unwrap());
}

#[test]
fn test_exists_by_identity_matches_windows_wsl_variants() {
    let repo = setup();
    let project = make_project(r"D:\Repos\App");
    repo.insert(&project).unwrap();

    assert!(repo.exists_by_identity("/mnt/d/repos/app").unwrap());
    assert!(repo
        .exists_by_identity(r"\\wsl.localhost\Ubuntu\mnt\d\REPOS\APP")
        .unwrap());
    assert!(!repo.exists_by_identity(r"D:\Repos\Other").unwrap());
}

#[test]
fn migrate_project_identities_deduplicates_and_is_idempotent() {
    let repo = setup();
    let mut first = make_project("/mnt/d/Repos/App");
    first.id = "first".to_string();
    first.created_at = "2026-01-01T00:00:00Z".to_string();
    let mut second = make_project(r"D:\repos\app");
    second.id = "second".to_string();
    second.created_at = "2026-01-02T00:00:00Z".to_string();
    let mut third = make_project(r"\\wsl$\Ubuntu\mnt\d\REPOS\APP");
    third.id = "third".to_string();
    third.created_at = "2026-01-03T00:00:00Z".to_string();
    let mut linux_a = make_project(r"\\wsl$\Ubuntu\home\User\App");
    linux_a.id = "linux-a".to_string();
    linux_a.created_at = "2026-01-04T00:00:00Z".to_string();
    let mut linux_b = make_project(r"\\wsl$\ubuntu\home\User\App");
    linux_b.id = "linux-b".to_string();
    linux_b.created_at = "2026-01-05T00:00:00Z".to_string();

    for project in [&first, &second, &third, &linux_a, &linux_b] {
        repo.insert(project).unwrap();
    }
    repo.update_alias(&second.id, Some("merged alias")).unwrap();
    repo.update_alias(&third.id, Some("later conflict"))
        .unwrap();

    let first_report = repo.migrate_project_identities().unwrap();
    assert_eq!(first_report.duplicates_removed, 2);
    let projects = repo.list().unwrap();
    assert_eq!(projects.len(), 3);

    let winner = projects
        .iter()
        .find(|project| project.id == "first")
        .unwrap();
    assert_eq!(winner.path, "/mnt/d/Repos/App");
    assert_eq!(winner.alias.as_deref(), Some("merged alias"));
    assert!(projects.iter().any(|project| {
        project.id == "linux-a" && project.path == r"\\wsl$\Ubuntu\home\User\App"
    }));
    assert!(projects.iter().any(|project| {
        project.id == "linux-b" && project.path == r"\\wsl$\ubuntu\home\User\App"
    }));

    assert_eq!(
        repo.migrate_project_identities().unwrap(),
        ProjectIdentityMigrationReport::default()
    );
}

#[cfg(unix)]
#[test]
fn migrate_project_identities_repairs_reachable_mnt_path_on_unix() {
    let current = std::env::current_dir().unwrap();
    let current = current.to_string_lossy().replace('\\', "/");
    if !current.starts_with("/mnt/") {
        return;
    }
    let broken = crate::utils::canonical_project_path(&current);
    assert_ne!(broken, current);

    let repo = setup();
    let mut project = make_project(&broken);
    project.id = "broken-cross-host-path".to_string();
    repo.insert(&project).unwrap();

    let first = repo.migrate_project_identities().unwrap();
    assert_eq!(first.projects_updated, 1);
    assert_eq!(repo.get(&project.id).unwrap().unwrap().path, current);
    assert_eq!(
        repo.migrate_project_identities().unwrap(),
        ProjectIdentityMigrationReport::default()
    );
}

#[test]
fn test_update_alias() {
    let repo = setup();
    let project = make_project("/tmp/alias-test");
    repo.insert(&project).unwrap();

    // 设置别名
    let updated = repo.update_alias(&project.id, Some("我的项目")).unwrap();
    assert!(updated);

    let found = repo.get(&project.id).unwrap().unwrap();
    assert_eq!(found.alias, Some("我的项目".to_string()));

    // 清除别名
    let updated = repo.update_alias(&project.id, None).unwrap();
    assert!(updated);

    let found = repo.get(&project.id).unwrap().unwrap();
    assert!(found.alias.is_none());
}
