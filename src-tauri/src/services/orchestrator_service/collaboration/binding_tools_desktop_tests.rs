//! `collaboration/binding_tools.rs` 的单元测试（docs/123 S6 第三片）：实现搬进了 `cc-panes-orchestrator`，这些测试
//! 要 src-tauri 的测试夹具（`test_support`：`TestApp` / `AppState::for_test`），原样留在桌面。
//! 外层补齐原文件的作用域（被测模块 + 原文件的导入），内层 `mod tests` 逐字未改。
use super::*;
use cc_panes_orchestrator::service::binding_tools::*;

#[cfg(test)]
mod tests {
    use super::super::test_support::*;
    use super::*;

    #[test]
    fn task_binding_query_fields_projection_keeps_only_requested_fields_and_id() {
        let mut item = test_pending_report_worker("projected");
        item.prompt = Some("x".repeat(5000));
        item.metadata = Some(serde_json::json!({ "large": "payload" }));
        let result = TaskBindingQueryResult {
            items: vec![item],
            total: 1,
            has_more: false,
            revision: Some("rev".to_string()),
        };
        let fields = vec![
            "title".to_string(),
            "status".to_string(),
            " updatedAt ".to_string(),
            "noSuchField".to_string(),
        ];

        let projected: serde_json::Value =
            serde_json::from_str(&task_binding_query_json(&result, Some(&fields)).unwrap())
                .unwrap();
        let object = projected["items"][0].as_object().unwrap();
        let mut keys: Vec<&str> = object.keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(keys, ["id", "status", "title", "updatedAt"]);
        assert_eq!(projected["total"], 1);
        assert_eq!(projected["hasMore"], false);
        assert_eq!(projected["revision"], "rev");

        // No / empty projection keeps the full legacy shape.
        for fields in [None, Some(&[][..]), Some(&[" ".to_string()][..])] {
            let full: serde_json::Value =
                serde_json::from_str(&task_binding_query_json(&result, fields).unwrap()).unwrap();
            assert!(full["items"][0]["prompt"].as_str().unwrap().len() == 5000);
            assert!(full["items"][0]["metadata"].is_object());
        }
    }

    #[test]
    fn compact_task_bindings_truncates_unicode_prompts_and_drops_metadata() {
        let mut short = test_pending_report_worker("short");
        short.prompt = Some("简短提示".to_string());
        short.metadata = Some(serde_json::json!({ "large": "payload" }));
        let mut long = test_pending_report_worker("long");
        long.prompt = Some("界".repeat(205));
        long.metadata = Some(serde_json::json!({ "large": "payload" }));
        let mut items = vec![short, long];

        compact_task_bindings(&mut items);

        assert_eq!(items[0].prompt.as_deref(), Some("简短提示"));
        assert_eq!(
            items[1]
                .prompt
                .as_ref()
                .unwrap()
                .chars()
                .take(200)
                .collect::<String>(),
            "界".repeat(200)
        );
        assert!(items[1]
            .prompt
            .as_ref()
            .unwrap()
            .ends_with("…（共 205 字）"));
        assert!(items.iter().all(|item| item.metadata.is_none()));
    }
}
