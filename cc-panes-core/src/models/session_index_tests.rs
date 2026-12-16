use super::{SessionIndexListParams, SessionIndexScope};

#[test]
fn session_index_list_params_require_selected_scope_value() {
    let workspace = SessionIndexListParams {
        scope: Some("workspace".to_string()),
        workspace_name: Some("  main  ".to_string()),
        limit: Some(25),
        offset: Some(50),
        ..SessionIndexListParams::default()
    }
    .into_query()
    .expect("workspace query");
    assert_eq!(
        workspace.scope,
        SessionIndexScope::Workspace("main".to_string())
    );
    assert_eq!((workspace.limit, workspace.offset), (25, 50));

    let missing_project = SessionIndexListParams {
        scope: Some("project".to_string()),
        project_path: Some("  ".to_string()),
        ..SessionIndexListParams::default()
    }
    .into_query();
    assert_eq!(
        missing_project.expect_err("project path is required"),
        "projectPath is required for project scope"
    );
}

#[test]
fn session_index_list_params_reject_unknown_scope_and_cli() {
    let invalid_scope = SessionIndexListParams {
        scope: Some("terminal".to_string()),
        ..SessionIndexListParams::default()
    }
    .into_query();
    assert_eq!(
        invalid_scope.expect_err("scope is invalid"),
        "Unsupported session index scope: terminal"
    );

    let invalid_cli = SessionIndexListParams {
        cli_filter: Some("gemini".to_string()),
        ..SessionIndexListParams::default()
    }
    .into_query();
    assert_eq!(
        invalid_cli.expect_err("cli is invalid"),
        "Unsupported session index CLI: gemini"
    );

    let pi = SessionIndexListParams {
        cli_filter: Some("pi".to_string()),
        ..SessionIndexListParams::default()
    }
    .into_query()
    .expect("Pi is a supported session index CLI");
    assert_eq!(pi.cli_filter.as_deref(), Some("pi"));
}
