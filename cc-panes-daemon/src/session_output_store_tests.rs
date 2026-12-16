use super::*;

#[test]
fn discard_cold_replay_output_removes_existing_file_and_tolerates_missing() {
    let dir = tempfile::tempdir().expect("temp dir");
    let app_paths = AppPaths::new(Some(dir.path().to_string_lossy().to_string()));
    write_session_output(&app_paths, "failed", &["No conversation found".to_string()])
        .expect("write output");
    assert!(app_paths.session_output_path("failed").exists());

    discard_cold_replay_output(&app_paths, "failed");
    assert!(!app_paths.session_output_path("failed").exists());
    // 再删一次（文件已不在）不应报错。
    discard_cold_replay_output(&app_paths, "failed");
}
