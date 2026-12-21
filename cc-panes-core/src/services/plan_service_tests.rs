use super::*;
use tempfile::TempDir;

struct Fixture {
    _data: TempDir,
    project: TempDir,
    svc: PlanService,
}

impl Fixture {
    fn project_path(&self) -> String {
        self.project.path().to_string_lossy().to_string()
    }
}

fn fixture() -> Fixture {
    let data = TempDir::new().expect("data dir");
    let project = TempDir::new().expect("project dir");
    let app_paths = Arc::new(AppPaths::new(Some(
        data.path().to_string_lossy().to_string(),
    )));
    let workspace_service = Arc::new(WorkspaceService::new(app_paths.workspaces_dir()));
    let svc = PlanService::new(app_paths, workspace_service);
    Fixture {
        _data: data,
        project,
        svc,
    }
}

fn write_plans(dir: &Path, files: &[(&str, &str)]) {
    fs::create_dir_all(dir).expect("create plans dir");
    for (name, content) in files {
        fs::write(dir.join(name), content).expect("write plan file");
    }
}

/// 旧位置 `<project>/.ccpanes/plans/`（只读兼容层）
fn project_with_plans(files: &[(&str, &str)]) -> Fixture {
    let fx = fixture();
    write_plans(&fx.project.path().join(".ccpanes").join("plans"), files);
    fx
}

#[test]
fn workspace_layer_wins_over_project_layers_and_dedups_by_name() {
    let fx = fixture();
    let project_path = fx.project_path();
    fx.svc
        .workspace_service
        .create_workspace("team", None)
        .expect("workspace");
    fx.svc
        .workspace_service
        .add_project("team", &project_path)
        .expect("add project");

    let ws_dir = fx.svc.app_paths.workspace_plans_dir("team");
    write_plans(
        &ws_dir,
        &[("a1b2c3d4_20260301_090000_shared.md", "workspace copy")],
    );
    write_plans(
        &project_dirs::machine_cache_entry(fx.project.path(), "plans"),
        &[
            ("a1b2c3d4_20260301_090000_shared.md", "cache copy"),
            ("a1b2c3d4_20260201_090000_cache-only.md", "cache"),
        ],
    );
    // The pre-0.13.13 in-project cache is still listed (same layer), duplicates collapse.
    write_plans(
        &fx.project.path().join(".ccpanes/.cache/plans"),
        &[
            ("a1b2c3d4_20260201_090000_cache-only.md", "old cache copy"),
            ("a1b2c3d4_20260115_090000_old-cache.md", "old cache"),
        ],
    );
    write_plans(
        &fx.project.path().join(".ccpanes/plans"),
        &[("a1b2c3d4_20260101_090000_legacy-only.md", "legacy")],
    );

    let entries = fx.svc.list_plans(&project_path).expect("list");
    let names: Vec<_> = entries.iter().map(|e| e.original_name.as_str()).collect();
    assert_eq!(
        names,
        vec![
            "shared.md",
            "cache-only.md",
            "old-cache.md",
            "legacy-only.md"
        ]
    );
    assert_eq!(entries[0].layer, PlanLayer::Workspace);
    assert_eq!(entries[1].layer, PlanLayer::ProjectCache);
    assert_eq!(entries[2].layer, PlanLayer::ProjectCache);
    assert_eq!(entries[3].layer, PlanLayer::ProjectLegacy);
    assert_eq!(
        fx.svc
            .get_plan_content(&project_path, "a1b2c3d4_20260301_090000_shared.md")
            .unwrap(),
        "workspace copy"
    );
    // 删除按同样的顺序定位：删的是工作空间那份，缓存那份随后浮上来
    fx.svc
        .delete_plan(&project_path, "a1b2c3d4_20260301_090000_shared.md")
        .unwrap();
    assert_eq!(
        fx.svc
            .get_plan_content(&project_path, "a1b2c3d4_20260301_090000_shared.md")
            .unwrap(),
        "cache copy"
    );
}

#[test]
fn project_without_workspace_has_no_workspace_dir() {
    let fx = fixture();
    let dirs = fx.svc.plan_dirs(&fx.project_path());
    assert_eq!(dirs.len(), 3);
    assert_eq!(dirs[0].0, PlanLayer::ProjectCache);
    assert!(!dirs[0].1.starts_with(fx.project.path()));
    assert_eq!(dirs[1].0, PlanLayer::ProjectCache);
    assert_eq!(dirs[2].0, PlanLayer::ProjectLegacy);
}

// ---- parse_file_name ----

#[test]
fn parse_file_name_with_session_prefix() {
    let (original, session, archived_at) =
        PlanService::parse_file_name("a1b2c3d4_20260215_143052_structured-kindling-canyon.md");
    assert_eq!(original, "structured-kindling-canyon.md");
    assert_eq!(session, "a1b2c3d4");
    assert_eq!(archived_at, "2026-02-15T14:30:52");
}

#[test]
fn parse_file_name_keeps_underscores_in_original_name() {
    let (original, session, _) =
        PlanService::parse_file_name("a1b2c3d4_20260215_143052_my_plan_v2.md");
    assert_eq!(original, "my_plan_v2.md");
    assert_eq!(session, "a1b2c3d4");
}

#[test]
fn parse_file_name_without_session_prefix() {
    let (original, session, archived_at) = PlanService::parse_file_name("20260215_143052_plan.md");
    assert_eq!(original, "plan.md");
    assert_eq!(session, "");
    assert_eq!(archived_at, "2026-02-15T14:30:52");
}

#[test]
fn parse_file_name_unparseable_returns_as_is() {
    let (original, session, archived_at) = PlanService::parse_file_name("random-plan.md");
    assert_eq!(original, "random-plan.md");
    assert_eq!(session, "");
    assert_eq!(archived_at, "");
}

#[test]
fn parse_timestamp_rejects_bad_lengths() {
    assert_eq!(
        PlanService::parse_timestamp("20260215", "143052"),
        "2026-02-15T14:30:52"
    );
    assert_eq!(PlanService::parse_timestamp("2026", "143052"), "");
    assert_eq!(PlanService::parse_timestamp("20260215", "1430"), "");
}

// ---- list_plans ----

#[test]
fn list_plans_returns_empty_when_dir_missing() {
    let fx = fixture();
    let entries = fx.svc.list_plans(&fx.project_path()).expect("list ok");
    assert!(entries.is_empty());
}

#[test]
fn list_plans_filters_md_and_sorts_desc_by_archived_at() {
    let dir = project_with_plans(&[
        ("a1b2c3d4_20260101_090000_old.md", "old"),
        ("a1b2c3d4_20260301_090000_new.md", "new content"),
        ("notes.txt", "ignored"),
    ]);
    let svc = &dir.svc;
    let entries = svc.list_plans(&dir.project_path()).expect("list ok");

    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0].original_name, "new.md");
    assert_eq!(entries[1].original_name, "old.md");
    assert_eq!(entries[0].size, "new content".len() as u64);
}

// ---- get_plan_content / delete_plan ----

#[test]
fn get_plan_content_reads_file() {
    let dir = project_with_plans(&[("a1b2c3d4_20260215_143052_p.md", "# Plan body")]);
    let svc = &dir.svc;
    let content = svc
        .get_plan_content(&dir.project_path(), "a1b2c3d4_20260215_143052_p.md")
        .expect("read ok");
    assert_eq!(content, "# Plan body");
}

#[test]
fn get_plan_content_rejects_path_traversal() {
    let dir = project_with_plans(&[]);
    let svc = &dir.svc;
    for bad in ["../secret.md", "a/b.md", "a\\b.md", "..\\up.md"] {
        let err = svc
            .get_plan_content(&dir.project_path(), bad)
            .expect_err("must reject traversal");
        assert_eq!(err, "Invalid file name");
    }
}

#[test]
fn get_plan_content_missing_file_errors() {
    let dir = project_with_plans(&[]);
    let svc = &dir.svc;
    let err = svc
        .get_plan_content(&dir.project_path(), "nope.md")
        .expect_err("missing file");
    assert_eq!(err, "Plan file not found");
}

#[test]
fn delete_plan_removes_file_and_rejects_traversal() {
    let dir = project_with_plans(&[("a1b2c3d4_20260215_143052_p.md", "x")]);
    let svc = &dir.svc;
    let project = dir.project_path();

    let err = svc
        .delete_plan(&project, "../p.md")
        .expect_err("must reject traversal");
    assert_eq!(err, "Invalid file name");

    svc.delete_plan(&project, "a1b2c3d4_20260215_143052_p.md")
        .expect("delete ok");
    assert!(svc.list_plans(&project).expect("list ok").is_empty());

    let err = svc
        .delete_plan(&project, "a1b2c3d4_20260215_143052_p.md")
        .expect_err("already deleted");
    assert_eq!(err, "Plan file not found");
}
