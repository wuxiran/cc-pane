use super::session_index_query;
use cc_panes_core::models::{SessionIndexListParams, SessionIndexScope};

#[test]
fn tauri_session_index_args_map_to_shared_query_params() {
    let query = session_index_query(SessionIndexListParams {
        scope: Some("project".to_string()),
        workspace_name: None,
        project_path: Some(" D:\\repo ".to_string()),
        query: Some(" search ".to_string()),
        cli_filter: Some("codex".to_string()),
        limit: Some(20),
        offset: Some(40),
    })
    .expect("project query");

    assert_eq!(
        query.scope,
        SessionIndexScope::Project("D:\\repo".to_string())
    );
    assert_eq!(query.query.as_deref(), Some("search"));
    assert_eq!(query.cli_filter.as_deref(), Some("codex"));
    assert_eq!((query.limit, query.offset), (20, 40));
}
