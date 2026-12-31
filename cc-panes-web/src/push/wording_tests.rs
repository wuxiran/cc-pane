use super::*;

fn workspace(name: &str, alias: Option<&str>, path: Option<&str>, projects: &[&str]) -> Workspace {
    serde_json::from_value(serde_json::json!({
        "id": name, "name": name, "alias": alias, "createdAt": "", "path": path,
        "projects": projects.iter().map(|p| serde_json::json!({"id": p, "path": p})).collect::<Vec<_>>(),
    }))
    .expect("workspace")
}

#[test]
fn place_names_the_workspace_first() {
    assert_eq!(
        place(Some("速客OMS"), Some("backend"), Some("codex")),
        "速客OMS · backend"
    );
    assert_eq!(
        place(Some("cc-pane"), Some("cc-pane"), Some("claude")),
        "cc-pane"
    );
    assert_eq!(
        place(None, Some("cc-pane"), Some("claude")),
        "cc-pane · claude"
    );
    assert_eq!(place(Some(" "), Some("cc-pane"), Some(" ")), "cc-pane");
    assert_eq!(folder(r"C:\work\demo"), Some("demo"));
    assert_eq!(folder("/w/demo/"), Some("demo"));
    assert_eq!(place(None, None, None), "CC-Panes 会话");
}

#[test]
fn task_skips_empty_and_injected_text() {
    assert_eq!(
        task([None, Some(" "), Some("[Image #1]"), Some("修推送文案")]).as_deref(),
        Some("修推送文案")
    );
    assert_eq!(
        task([
            Some("This session is being continued from a previous conversation that ran out"),
            Some("修登录")
        ])
        .as_deref(),
        Some("修登录")
    );
    assert_eq!(task([None, None]), None);
    assert_eq!(about(Some("修登录"), "做完了"), "「修登录」做完了");
    assert_eq!(about(None, "做完了"), "做完了");
}

#[test]
fn workspace_of_cwd_picks_the_most_specific_root() {
    let all = [
        workspace("outer", None, Some("/w"), &[]),
        workspace("oms", Some("速客OMS"), None, &["/w/oms/backend/"]),
    ];
    assert_eq!(
        workspace_of_cwd(&all, "/w/oms/backend/src").as_deref(),
        Some("速客OMS")
    );
    assert_eq!(
        workspace_of_cwd(&all, "/w/oms/backend2").as_deref(),
        Some("outer")
    );
    assert_eq!(workspace_of_cwd(&all, "/x"), None);
    assert_eq!(workspace_label(&all, "oms"), "速客OMS");
    assert_eq!(workspace_label(&all, "gone"), "gone");
}
