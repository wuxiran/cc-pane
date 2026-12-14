use super::{desktop_moves_past_window, follower, on_both};
use crate::models::Project;
use crate::repository::ProjectRepository;

fn project(id: &str, path: &str) -> Project {
    Project {
        id: id.to_string(),
        name: path.rsplit('/').next().unwrap_or("p").to_string(),
        path: path.to_string(),
        created_at: "2026-01-01T00:00:00Z".to_string(),
        alias: None,
    }
}

#[test]
fn project_repository_matrix() {
    on_both(|side| {
        let repo = ProjectRepository::new(side.db.clone());
        repo.insert(&project("a", "/tmp/project-a")).unwrap();
        repo.insert(&project("b", r"D:\Repos\App")).unwrap();
        let duplicate = repo.insert(&project("c", "/tmp/project-a")).unwrap_err();
        assert!(
            duplicate.contains("Project already exists"),
            "{}: {duplicate}",
            side.label
        );

        assert_eq!(repo.list().unwrap().len(), 2, "{}", side.label);
        assert_eq!(repo.get("a").unwrap().unwrap().path, "/tmp/project-a");
        assert!(repo.get("missing").unwrap().is_none());
        assert!(
            repo.exists_by_path("/tmp/project-a").unwrap(),
            "{}",
            side.label
        );
        assert!(!repo.exists_by_path("/tmp/nope").unwrap());
        assert!(
            repo.exists_by_identity("/mnt/d/repos/app").unwrap(),
            "{}",
            side.label
        );

        assert!(repo.update_name("a", "renamed").unwrap());
        assert!(!repo.update_name("missing", "x").unwrap());
        assert!(repo.update_alias("a", Some("alias")).unwrap());
        let a = repo.get("a").unwrap().unwrap();
        assert_eq!(
            (a.name.as_str(), a.alias.as_deref()),
            ("renamed", Some("alias")),
            "{}",
            side.label
        );

        let report = repo.migrate_project_identities().unwrap();
        assert_eq!(report.duplicates_removed, 0, "{}", side.label);
        assert_eq!(repo.list().unwrap().len(), 2);

        assert!(repo.delete("b").unwrap(), "{}", side.label);
        assert!(!repo.delete("b").unwrap());

        let on_disk = ProjectRepository::new(side.desktop.clone());
        assert_eq!(
            on_disk.get("a").unwrap().unwrap().name,
            "renamed",
            "{}",
            side.label
        );
        assert!(on_disk.get("b").unwrap().is_none());
    });
}

#[test]
fn project_follower_write_outside_window_is_refused() {
    let side = follower();
    let repo = ProjectRepository::new(side.db.clone());
    desktop_moves_past_window(&side);
    let error = repo.insert(&project("a", "/tmp/project-a")).unwrap_err();
    assert!(error.contains("DB_SCHEMA_OUT_OF_WINDOW"), "{error}");
    assert!(ProjectRepository::new(side.desktop.clone())
        .list()
        .unwrap()
        .is_empty());
}
