use super::*;

fn manifest(pid: u32, token: &str) -> DaemonManifest {
    DaemonManifest {
        addr: "127.0.0.1:1".to_string(),
        token: token.to_string(),
        pid,
        started_at: 0,
    }
}

#[test]
fn decide_manifest_action_table() {
    // (场景, manifest, 本进程有活会话, 探活结果——None 表示绝不允许探活, 期望动作)
    let cases = [
        (
            "own manifest keeps running",
            Some(manifest(42, "tok")),
            false,
            None,
            ManifestAction::KeepRunning,
        ),
        (
            "live foreign manifest shuts down",
            Some(manifest(99, "other")),
            false,
            Some(true),
            ManifestAction::Shutdown,
        ),
        // 有活会话推迟换代：保住会话，旧 daemon 继续跑
        (
            "live foreign manifest keeps old daemon when it has sessions",
            Some(manifest(99, "other")),
            true,
            Some(true),
            ManifestAction::KeepRunning,
        ),
        (
            "dead foreign manifest rewrites",
            Some(manifest(99, "other")),
            false,
            Some(false),
            ManifestAction::Rewrite,
        ),
        (
            "missing manifest rewrites",
            None,
            false,
            None,
            ManifestAction::Rewrite,
        ),
        // pid 复用：同 pid 不同 token，不探活直接重写
        (
            "same pid different token rewrites without probe",
            Some(manifest(42, "stale-token")),
            false,
            None,
            ManifestAction::Rewrite,
        ),
    ];
    for (label, m, has_sessions, probe, expected) in cases {
        let action = decide_manifest_action(m.as_ref(), 42, "tok", has_sessions, |_| {
            probe.unwrap_or_else(|| panic!("{label}: must not probe"))
        });
        assert_eq!(action, expected, "{label}");
    }
}

#[test]
fn unrecoverable_manifest_shuts_down_only_without_sessions() {
    // Windows 上 daemon 退出 = Job Object 瞬杀整棵 CLI 树，所以有会话时必须留着。
    assert!(!should_shutdown_on_unrecoverable_manifest(true));
    assert!(should_shutdown_on_unrecoverable_manifest(false));
}
