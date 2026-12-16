use super::*;

#[test]
fn child_keeps_task_lease_when_the_host_descriptor_closes() {
    let temporary = tempfile::tempdir().unwrap();
    let directory = temporary.path().join("task-verification/test-task");
    let lease = try_lock(&directory).unwrap().unwrap();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let mut command = tokio::process::Command::new("/bin/sh");
        command.args(["-c", "sleep 0.2"]);
        lease.inherit_into(&mut command);
        let mut child = command.spawn().unwrap();
        drop(lease);
        assert!(try_lock(&directory).unwrap().is_none());
        child.wait().await.unwrap();
        assert!(try_lock(&directory).unwrap().is_some());
    });
}

#[test]
fn completed_operation_explicitly_releases_a_fork_inherited_descriptor() {
    let temporary = tempfile::tempdir().unwrap();
    let directory = temporary.path().join("task-verification/finished-task");
    let lease = try_lock(&directory).unwrap().unwrap();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let mut command = tokio::process::Command::new("/bin/sh");
        command.args(["-c", "sleep 0.2"]);
        // Simulate an unrelated fork retaining the open file description.
        lease.inherit_into(&mut command);
        let mut child = command.spawn().unwrap();
        lease.finish(Ok(())).unwrap();
        assert!(try_lock(&directory).unwrap().is_some());
        child.wait().await.unwrap();
    });
}

fn evidence() -> TaskVerificationEvidence {
    serde_json::from_value(serde_json::json!({
        "id": "evidence", "taskId": "test-task", "command": "echo ok", "cwd": "/repo",
        "startedAt": "2026-10-19T00:00:00Z", "completedAt": "2026-10-19T00:00:01Z",
        "durationMs": 1000, "timeoutSecs": 5, "exitCode": 0, "signal": null,
        "timedOut": false, "stdout": "private output", "stderr": "",
        "outputTruncated": false, "executionError": null, "originalFingerprint": "before",
        "finalFingerprint": "before", "codeChangedDuringRun": false,
        "observationError": null, "freshness": "current"
    }))
    .unwrap()
}

#[test]
fn managed_directories_and_evidence_are_private() {
    use std::os::unix::fs::PermissionsExt;
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path().join("task-verification");
    let directory = root.join("test-task");
    std::fs::create_dir_all(&directory).unwrap();
    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o755)).unwrap();
    let _lease = try_lock(&directory).unwrap().unwrap();
    save(&directory, &evidence()).unwrap();
    for path in [&root, &directory] {
        assert_eq!(
            std::fs::metadata(path).unwrap().permissions().mode() & 0o777,
            0o700
        );
    }
    for name in ["execution.lock", "evidence.json"] {
        assert_eq!(
            std::fs::metadata(directory.join(name))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
    }
}

#[test]
fn rejects_symlink_managed_root_and_task_directory() {
    use std::os::unix::fs::symlink;
    let temporary = tempfile::tempdir().unwrap();
    let outside = temporary.path().join("outside");
    std::fs::create_dir(&outside).unwrap();
    let root = temporary.path().join("task-verification");
    let directory = root.join("test-task");
    symlink(&outside, &root).unwrap();
    assert!(try_lock(&directory).is_err());
    assert!(save(&directory, &evidence()).is_err());
    std::fs::remove_file(&root).unwrap();
    std::fs::create_dir(&root).unwrap();
    symlink(&outside, &directory).unwrap();
    assert!(try_lock(&directory).is_err());
    assert!(save(&directory, &evidence()).is_err());
    assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 0);
}
