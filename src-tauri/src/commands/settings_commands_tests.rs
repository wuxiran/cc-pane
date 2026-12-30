use super::*;
use crate::repository::{Database, TaskQueueRepository};

#[test]
fn login_startup_error_code_survives_into_the_serialized_command_error() {
    let dir = tempfile::tempdir().unwrap();
    let service = SettingsService::new_with_config_path(dir.path().join("config.toml"));
    let enable = serde_json::from_str(r#"{"loginStartup":true}"#).unwrap();
    let error = service
        .update_desktop_settings(service.get_settings(), enable, |_, _| {
            login_registration(Err(cc_panes_core::utils::AppError::coded(
                "LOGIN_STARTUP_NONDEFAULT_PROFILE",
                "custom profile",
            )))
        })
        .unwrap_err();
    // Same conversion as the command's `?` into `AppResult`.
    let command_error = crate::utils::AppError::from(error);
    assert_eq!(
        serde_json::to_value(&command_error).unwrap(),
        serde_json::json!({
            "code": "LOGIN_STARTUP_NONDEFAULT_PROFILE",
            "message": "custom profile",
        })
    );
}

#[test]
fn first_non_empty_skips_blank_values() {
    assert_eq!(
        first_non_empty(["", "   ", "value", "later"]),
        Some("value".to_string())
    );
    // 全部空白时返回 None
    assert_eq!(first_non_empty(["", "  ", "\t"]), None);
}

#[test]
fn task_queue_setting_syncs_sqlite_runtime_before_returning() {
    let image_root = tempfile::tempdir().unwrap();
    let trusted_root = tempfile::tempdir().unwrap();
    let repository = Arc::new(TaskQueueRepository::new(Arc::new(
        Database::new_fallback().unwrap(),
    )));
    let service = TaskQueueService::new(
        repository.clone(),
        image_root.path().to_path_buf(),
        trusted_root.path().to_path_buf(),
    );
    let before = repository.runtime().unwrap();

    sync_task_queue_setting(&service, false, 42).unwrap();

    let after = repository.runtime().unwrap();
    assert!(!after.enabled);
    assert!(after.dispatch_generation > before.dispatch_generation);
}

#[test]
fn truncate_cli_launcher_output_limits_by_chars() {
    // 上限以内原样保留
    let text = "a".repeat(600);
    assert_eq!(truncate_cli_launcher_output(&text), text);

    // 超出上限追加省略号；按字符而非字节计数
    for unit in ["a", "汉"] {
        let truncated = truncate_cli_launcher_output(&unit.repeat(601));
        assert_eq!(truncated.chars().count(), 603, "unit: {unit}");
        assert!(truncated.ends_with("..."));
    }
}

#[test]
fn copy_if_exists_is_noop_for_missing_source() {
    let temp = tempfile::tempdir().unwrap();
    let src = temp.path().join("missing.db");
    let dst = temp.path().join("copy.db");
    copy_if_exists(&src, &dst).unwrap();
    assert!(!dst.exists());
}

#[test]
fn copy_dir_recursive_copies_nested_files_and_count_matches() {
    let temp = tempfile::tempdir().unwrap();
    let src = temp.path().join("src");
    std::fs::create_dir_all(src.join("nested")).unwrap();
    std::fs::write(src.join("a.txt"), "a").unwrap();
    std::fs::write(src.join("nested").join("b.txt"), "bb").unwrap();

    let dst = temp.path().join("dst");
    copy_dir_recursive(&src, &dst).unwrap();

    assert_eq!(std::fs::read_to_string(dst.join("a.txt")).unwrap(), "a");
    assert_eq!(
        std::fs::read_to_string(dst.join("nested").join("b.txt")).unwrap(),
        "bb"
    );
    assert_eq!(count_files(&src), 2);
    assert_eq!(count_files(&dst), 2);
}

#[test]
fn verify_copy_passes_for_missing_source() {
    let temp = tempfile::tempdir().unwrap();
    verify_copy(temp.path().join("none").as_path(), temp.path()).unwrap();
}

#[test]
fn verify_copy_fails_when_target_missing_or_size_mismatch() {
    let temp = tempfile::tempdir().unwrap();
    let src = temp.path().join("src.db");
    std::fs::write(&src, "1234").unwrap();
    assert!(verify_copy(&src, &temp.path().join("missing.db")).is_err());

    let dst = temp.path().join("dst.db");
    std::fs::write(&dst, "12").unwrap();
    let result = verify_copy(&src, &dst);
    assert!(result.is_err());
    assert!(result.unwrap_err().to_string().contains("size mismatch"));
}

#[test]
fn collect_workspace_summaries_reads_valid_and_skips_broken() {
    let temp = tempfile::tempdir().unwrap();
    let workspaces = temp.path();

    let valid = workspaces.join("alpha");
    std::fs::create_dir_all(&valid).unwrap();
    std::fs::write(
        valid.join("workspace.json"),
        r#"{"id":"ws-1","name":"alpha","createdAt":"2026-01-01","projects":[],"path":"D:/ws/alpha"}"#,
    )
    .unwrap();

    let broken = workspaces.join("broken");
    std::fs::create_dir_all(&broken).unwrap();
    std::fs::write(broken.join("workspace.json"), "not json").unwrap();

    // 无 workspace.json 的目录应被跳过
    std::fs::create_dir_all(workspaces.join("empty")).unwrap();

    let summaries = collect_workspace_summaries(workspaces);
    assert_eq!(summaries.len(), 1);
    assert_eq!(summaries[0].name, "alpha");
    assert_eq!(summaries[0].project_count, 0);
    assert_eq!(summaries[0].path.as_deref(), Some("D:/ws/alpha"));
}

#[test]
fn collect_workspace_summaries_handles_missing_dir() {
    let temp = tempfile::tempdir().unwrap();
    let summaries = collect_workspace_summaries(&temp.path().join("nonexistent"));
    assert!(summaries.is_empty());
}
