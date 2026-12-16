use super::*;
#[test]
fn native_inputs_and_tools_are_not_acp_wire_messages() {
    assert_eq!(
        input(&[json!({"type":"image","mimeType":"image/png","data":"abc"})]).unwrap()[0]["url"],
        "data:image/png;base64,abc"
    );
    assert!(input(&[json!({"type":"unknown"})]).is_err());
    let file = item_update(&json!({"type":"fileChange","id":"f","status":"completed","changes":[{"path":"a","diff":"@@ -1 +1 @@"}]}),true).unwrap();
    assert_eq!(file["kind"], "edit");
    assert_eq!(file["content"][0]["type"], "content"); // A patch is not a complete undo authority.
    assert!(file["content"][0].get("oldText").is_none());
    assert_eq!(
        mode_policy("workspace-write").unwrap()["type"],
        "workspaceWrite"
    );
    assert!(mode_policy("yolo-by-default").is_err());
}

#[test]
fn mcp_and_dynamic_images_render_once_without_raw_base64_dump() {
    let data = "c2NyZWVuc2hvdC1ieXRlcw==";
    let mcp = item_update(&json!({"type":"mcpToolCall","id":"shot","tool":"screenshot","status":"completed",
        "result":{"content":[{"type":"text","text":"Screenshot ready"},{"type":"image","mimeType":"image/png","data":data}]}}), true).unwrap();
    assert_eq!(mcp["content"][0]["content"]["text"], "Screenshot ready");
    assert_eq!(mcp["content"][1]["content"]["type"], "image");
    assert_eq!(mcp["content"][1]["content"]["data"], data);
    assert!(!mcp["rawInput"].to_string().contains(data));
    assert!(!mcp["rawOutput"].to_string().contains(data));
    let dynamic = item_update(&json!({"type":"dynamicToolCall","id":"dynamic","tool":"image","status":"completed",
        "contentItems":[{"type":"inputText","text":"Result"},{"type":"inputImage","imageUrl":format!("data:image/png;base64,{data}")}] }), true).unwrap();
    assert_eq!(dynamic["content"][0]["content"]["text"], "Result");
    assert_eq!(dynamic["content"][1]["content"]["data"], data);
    assert!(!dynamic["rawOutput"].to_string().contains(data));
}

#[test]
fn streamed_terminal_reference_survives_missing_aggregate_on_completion() {
    let item = json!({"type":"commandExecution","id":"command","command":"build","status":"completed","aggregatedOutput":null});
    let started = item_update(&item, false).unwrap();
    let completed = item_update(&item, true).unwrap();
    assert_eq!(started["content"], completed["content"]);
    assert_eq!(completed["content"][0]["terminalId"], "command");
    assert_eq!(completed["status"], "completed");
}

#[test]
fn image_only_history_keeps_user_blocks_and_never_reads_image_paths() {
    let temp = tempfile::tempdir().unwrap();
    let private = temp.path().join("secret.png");
    std::fs::write(&private, "private file content").unwrap();
    let updates = history_user_updates(&json!({"type":"userMessage","content":[
        {"type":"image","url":"data:image/png;base64,c2NyZWVuc2hvdA=="},
        {"type":"localImage","path":private},
        {"type":"image","fileId":"file-id"}
    ]}));
    assert_eq!(updates.len(), 3);
    assert!(updates
        .iter()
        .all(|update| update["sessionUpdate"] == "user_message_chunk"));
    assert_eq!(updates[0]["content"]["type"], "image");
    assert!(updates[1]["content"]["text"]
        .as_str()
        .unwrap()
        .contains("secret.png"));
    assert!(updates[2]["content"]["text"]
        .as_str()
        .unwrap()
        .contains("file-id"));
    assert!(!serde_json::to_string(&updates)
        .unwrap()
        .contains("private file content"));
}

#[test]
fn untrusted_image_references_are_visible_without_fetching_or_active_markup() {
    let output =
        output_block(&json!({"type":"inputImage","imageUrl":"https://example.com/image.png"}));
    assert_eq!(output["content"]["type"], "text");
    assert!(output["content"]["text"]
        .as_str()
        .unwrap()
        .contains("https://example.com/image.png"));
    let svg = output_block(&json!({"type":"image","mimeType":"image/svg+xml","data":"PHN2Zy8+"}));
    assert_eq!(svg["content"]["type"], "text");
    assert!(!svg.to_string().contains("PHN2Zy8+"));
}
