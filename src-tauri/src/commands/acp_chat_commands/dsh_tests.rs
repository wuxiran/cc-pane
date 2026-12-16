use super::*;

fn workspace(id: &str, path: Option<&str>, projects: &[&str]) -> Workspace {
    let mut value = json!({
        "id": id,
        "name": id,
        "createdAt": "2026-12-04T00:00:00Z",
        "projects": projects
            .iter()
            .enumerate()
            .map(|(i, p)| json!({"id": format!("{id}-{i}"), "path": p}))
            .collect::<Vec<_>>(),
    });
    if let Some(path) = path {
        value["path"] = json!(path);
    }
    serde_json::from_value(value).expect("workspace fixture")
}

#[test]
fn cwd_maps_to_the_most_specific_workspace() {
    let root = tempfile::tempdir().unwrap();
    let outer = root.path().join("outer");
    let inner = outer.join("repo");
    let deep = inner.join("src");
    std::fs::create_dir_all(&deep).unwrap();
    let list = vec![
        workspace("broad", Some(outer.to_str().unwrap()), &[]),
        workspace("narrow", None, &[inner.to_str().unwrap()]),
    ];
    assert_eq!(
        workspace_path_for(&list, &deep).as_deref(),
        Some("ccpanes-workspace/narrow")
    );
    assert_eq!(
        workspace_path_for(&list, &outer).as_deref(),
        Some(outer.to_str().unwrap())
    );
    assert_eq!(workspace_path_for(&list, root.path()), None);
}

#[test]
fn skill_dirs_point_at_the_level_dsh_scans() {
    let data = tempfile::tempdir().unwrap();
    let paths = AppPaths::new(Some(data.path().to_string_lossy().into_owned()));
    let repo = data.path().join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let builtin = paths.skills_dir().join("builtin").join("skills");
    let user = paths.user_skills_dir();
    let ws = paths.workspace_skills_root("ws").join("skills");
    for dir in [&builtin, &user, &ws] {
        std::fs::create_dir_all(dir).unwrap();
    }
    let list = vec![workspace("ws", None, &[repo.to_str().unwrap()])];
    let expect = |dirs: &[&PathBuf]| -> Vec<String> {
        dirs.iter()
            .map(|d| d.to_string_lossy().into_owned())
            .collect()
    };
    // 工作空间 > 用户 > 内置；内置必须是 builtin/skills 而不是 builtin。
    assert_eq!(
        skill_dirs(&paths, &list, Some(&repo)),
        expect(&[&ws, &user, &builtin])
    );
    assert_eq!(skill_dirs(&paths, &list, None), expect(&[&user, &builtin]));
    std::fs::remove_dir_all(&user).unwrap();
    assert_eq!(skill_dirs(&paths, &list, None), expect(&[&builtin]));
}

#[test]
fn shared_mcp_entries_are_http_and_never_shadow_ccpanes() {
    let urls = std::collections::HashMap::from([
        (
            "wechat".to_string(),
            "http://127.0.0.1:3102/mcp".to_string(),
        ),
        ("ccpanes".to_string(), "http://127.0.0.1:1/mcp".to_string()),
        (
            "cc-memory".to_string(),
            "http://127.0.0.1:3101/mcp".to_string(),
        ),
    ]);
    let servers = shared_mcp_servers(urls);
    assert_eq!(servers.len(), 2);
    assert_eq!(servers[0]["name"], "cc-memory");
    assert!(servers.iter().all(|s| s["type"] == "http"));
}
