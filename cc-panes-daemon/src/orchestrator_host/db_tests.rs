use super::*;

/// 与桌面同一条规则：只有最近 500 次启动算 WSL 信号。
#[test]
fn the_wsl_launch_signal_uses_the_desktops_recent_window() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("data.db");
    let desktop = Database::new(path.clone()).expect("desktop db");
    {
        let conn = desktop.connection().expect("conn");
        let insert = |at: usize, kind: &str| {
            conn.execute(
                &format!(
                    "INSERT INTO launch_history (project_id, project_name, project_path, launched_at, runtime_kind)
                         VALUES ('p{at}', 'p', '/p', '2026-01-01T{:02}:{:02}:00Z', '{kind}')",
                    at / 60,
                    at % 60
                ),
                [],
            )
            .expect("insert");
        };
        // 最老的一条是 WSL，之后 500 条本地：WSL 落在窗口外。
        insert(0, "wsl");
        for at in 1..=orchestrator_bind::WSL_SIGNAL_RECENT_LAUNCHES {
            insert(at, "local");
        }
    }
    let host = HostDb::open(&path).expect("follower");
    assert!(!host.wsl_launch_history().expect("read"));
    desktop
        .connection()
        .expect("conn")
        .execute(
            "INSERT INTO launch_history (project_id, project_name, project_path, launched_at, runtime_kind)
                 VALUES ('p-new', 'p', '/p', '2026-02-01T00:00:00Z', 'wsl')",
            [],
        )
        .expect("insert");
    assert!(host.wsl_launch_history().expect("read"));
}
