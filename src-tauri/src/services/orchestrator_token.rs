//! Orchestrator Bearer 令牌的共享句柄：类型在 `cc_panes_orchestrator::token`（docs/123 S6），
//! 这里只留依赖 `OrchestratorService` 的轮换测试。

pub use cc_panes_orchestrator::token::OrchestratorToken;

#[cfg(test)]
mod tests {
    #[test]
    fn orchestrator_rotation_invalidates_old_token_and_persists_new_one() {
        let dir = tempfile::tempdir().expect("tempdir");
        let paths = crate::utils::AppPaths::with_config_dir(
            dir.path().join("config"),
            Some(dir.path().to_string_lossy().to_string()),
        );
        let data_dir = paths.data_dir().to_path_buf();
        std::fs::create_dir_all(&data_dir).expect("data dir");
        // 上一轮留下的 manifest：新实例会沿用其中的令牌
        cc_panes_core::utils::orchestrator_manifest_lifecycle::publish(
            &data_dir,
            serde_json::json!({"pid": 1, "startedAt": 1, "mcpServers": {"ccpanes": {
                "type": "http",
                "url": "http://127.0.0.1:47822/mcp?token=persisted-old",
                "headers": {"Authorization": "Bearer persisted-old"}}}}),
        )
        .expect("publish");
        let service = crate::services::OrchestratorService::new(&paths);
        assert_eq!(service.token(), "persisted-old");
        // 路由 / 重负载门禁持有的是同一个句柄
        let routes_handle = service.shared_token();

        // Reusing the token does not mean this process owns the previous manifest.
        assert!(service.rotate_token(&data_dir).is_err());
        assert_eq!(service.token(), "persisted-old");
        let (pid, started_at) = service.manifest_identity();
        cc_panes_core::utils::orchestrator_manifest_lifecycle::publish(
            &data_dir,
            serde_json::json!({"pid":pid,"startedAt":started_at,"mcpServers":{"ccpanes":{
                "url":"http://127.0.0.1:12345/mcp?token=persisted-old",
                "headers":{"Authorization":"Bearer persisted-old"}}}}),
        )
        .unwrap();
        let next = service.rotate_token(&data_dir).expect("rotate");
        assert_ne!(next, "persisted-old");
        assert_eq!(service.token(), next);
        assert!(
            !routes_handle.matches("persisted-old"),
            "old token must stop working"
        );
        assert!(routes_handle.matches(&next));
        // 重启后沿用新令牌，而不是把旧令牌复活
        let (_, persisted) = cc_panes_core::utils::orchestrator_manifest::read_endpoint(&data_dir)
            .expect("manifest");
        assert_eq!(persisted, next);
        let restarted = crate::services::OrchestratorService::new(&paths);
        assert_eq!(restarted.token(), next);
        service.shutdown();
        assert!(service.rotate_token(&data_dir).is_err());
        assert_eq!(service.token(), next);
    }
}
