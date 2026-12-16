use super::*;

/// 用 serde 构造夹具而非逐字段填：Workspace 有二十来个字段且还在长，
/// 手写结构体字面量会让每次加字段都打挂这里的测试。
fn workspace(name: &str, archived: bool, projects: serde_json::Value) -> Workspace {
    let mut value = serde_json::json!({
        "id": name,
        "name": name,
        "createdAt": "2026-08-14T00:00:00Z",
        "projects": projects,
    });
    if archived {
        value["archivedAt"] = serde_json::json!("2026-08-14T00:00:00Z");
    }
    serde_json::from_value(value).expect("workspace fixture")
}

fn project(id: &str, path: &str) -> serde_json::Value {
    serde_json::json!({ "id": id, "path": path, "alias": null })
}

fn paths_of(workspaces: Vec<Workspace>) -> Vec<String> {
    active_entries_of(workspaces)
        .into_iter()
        .map(|entry| entry.path)
        .collect()
}

fn archived_project(id: &str, path: &str) -> serde_json::Value {
    let mut v = project(id, path);
    v["archivedAt"] = serde_json::json!("2026-08-14T00:00:00Z");
    v
}

/// 真实存在的目录。不能拿仓库里的相对路径充数：`cargo test` 的进程 cwd 是
/// **包目录**（src-tauri/）而非仓库根，`classify_path` 会把它判成 Missing
/// 然后过滤掉，测试就变成在验证「什么都收不到」。
fn real_dir(root: &tempfile::TempDir, name: &str) -> String {
    let dir = root.path().join(name);
    std::fs::create_dir_all(&dir).unwrap();
    dir.to_string_lossy().to_string()
}

/// 跨**全部**工作空间收集，而不是只收当前那一个——这正是方案 2 的目的。
/// 旧实现按 workspace_path 只 `.find()` 一个工作空间，其余项目永远推不出去。
#[test]
fn collects_projects_across_every_workspace() {
    let root = tempfile::tempdir().unwrap();
    let a = real_dir(&root, "alpha");
    let b = real_dir(&root, "beta");
    let paths = paths_of(vec![
        workspace("one", false, serde_json::json!([project("p1", &a)])),
        workspace("two", false, serde_json::json!([project("p2", &b)])),
    ]);
    assert_eq!(paths.len(), 2, "两个工作空间的项目都要收进来");
}

/// 归档的工作空间与归档的项目都不推：`archivedAt` 是逻辑删除标记，
/// 推过去等于在 dsh 侧把用户已经收起来的东西复活一遍。
#[test]
fn archived_workspaces_and_projects_are_skipped() {
    let root = tempfile::tempdir().unwrap();
    let live = real_dir(&root, "live");
    let other = real_dir(&root, "other");
    let paths = paths_of(vec![
        workspace(
            "archived-ws",
            true,
            serde_json::json!([project("p1", &live)]),
        ),
        workspace(
            "live-ws",
            false,
            serde_json::json!([archived_project("p2", &other), project("p3", &live)]),
        ),
    ]);
    assert_eq!(paths, vec![live]);
}

/// 同一个仓库在多个工作空间各注册一次时只推一条，否则 dsh 的工作区列表里
/// 会出现看着一模一样的重复条目。
#[test]
fn duplicate_registrations_collapse_to_one_entry() {
    let root = tempfile::tempdir().unwrap();
    let same = real_dir(&root, "same");
    let paths = paths_of(vec![
        workspace("one", false, serde_json::json!([project("p1", &same)])),
        workspace("two", false, serde_json::json!([project("p2", &same)])),
    ]);
    assert_eq!(paths.len(), 1);
}

/// 回归守卫：只丢弃**确定不存在**的路径，无法验证的必须保留。
///
/// SSH 项目与「WSL 发行版没运行」都判为 Unverifiable。顺手把它们一起丢掉，
/// 用户会发现自己的远程项目莫名其妙没被注入，且没有任何报错。
#[test]
fn missing_paths_are_dropped_but_unverifiable_ones_are_kept() {
    let mut ssh = project("ssh", "/remote/repo");
    ssh["ssh"] = serde_json::json!({ "host": "example", "remotePath": "/remote/repo" });

    let paths = paths_of(vec![workspace(
        "one",
        false,
        serde_json::json!([project("gone", "D:/definitely/not/here"), ssh]),
    )]);

    assert_eq!(
        paths,
        vec!["/remote/repo".to_string()],
        "确定不存在的丢弃，无法验证的保留"
    );
}

/// dsh 的下拉只有一层：标题必须带上工作空间名，用户才分得清
/// 「这个项目属于哪个工作空间」。别名优先于目录名。
#[test]
fn titles_carry_the_workspace_name() {
    let root = tempfile::tempdir().unwrap();
    let a = real_dir(&root, "repo-a");
    let b = real_dir(&root, "repo-b");
    let mut aliased = project("p2", &b);
    aliased["alias"] = serde_json::json!("后台");
    let mut ws = workspace(
        "宝管家",
        false,
        serde_json::json!([project("p1", &a), aliased]),
    );
    ws.alias = Some("  ".to_string()); // 空白别名不算
    let titles: Vec<String> = active_entries_of(vec![ws])
        .into_iter()
        .map(|entry| entry.title)
        .collect();
    assert_eq!(titles, vec!["宝管家 · repo-a", "宝管家 · 后台"]);
}

/// 配了根目录的工作空间先推一条「工作空间本身」，其项目紧随其后；
/// 项目恰好就是根目录时只留工作空间那一条。
#[test]
fn workspace_root_comes_first_and_absorbs_an_identical_project() {
    let root = tempfile::tempdir().unwrap();
    let ws_root = real_dir(&root, "ws");
    let inner = real_dir(&root, "ws/inner");
    let other = real_dir(&root, "elsewhere");
    let mut one = workspace(
        "one",
        false,
        serde_json::json!([project("same", &ws_root), project("inner", &inner)]),
    );
    one.path = Some(ws_root.clone());
    let two = workspace("two", false, serde_json::json!([project("o", &other)]));
    let entries = active_entries_of(vec![one, two]);
    let got: Vec<(&str, &str)> = entries
        .iter()
        .map(|entry| (entry.path.as_str(), entry.title.as_str()))
        .collect();
    assert_eq!(
        got,
        vec![
            (ws_root.as_str(), "one"),
            (inner.as_str(), "one · inner"),
            (other.as_str(), "two · elsewhere"),
        ]
    );
}

#[test]
fn last_segment_handles_both_separators() {
    assert_eq!(last_segment("/a/b/repo/"), "repo");
    assert_eq!(last_segment(r"D:\code\repo"), "repo");
    assert_eq!(last_segment("/"), "/");
}
