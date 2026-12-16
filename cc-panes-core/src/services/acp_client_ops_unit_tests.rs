use super::*;

#[test]
fn window_lines_is_one_based_and_clamps() {
    let text = "a\nb\nc\nd\n";
    assert_eq!(window_lines(text, None, None), text);
    assert_eq!(window_lines(text, Some(2), Some(2)), "b\nc\n");
    assert_eq!(window_lines(text, Some(4), None), "d\n");
    assert_eq!(window_lines(text, Some(9), Some(1)), "");
    assert_eq!(window_lines(text, None, Some(1)), "a\n");
    assert_eq!(
        window_lines(text, Some(0), Some(1)),
        "a\n",
        "line 0 treated as 1"
    );
}

#[test]
fn output_buffer_truncates_from_front_on_utf8_boundary() {
    let mut state = TerminalOutputState::default();
    state.push("héllo".as_bytes(), 5);
    // "héllo" 是 6 字节；上限 5 → 砍 1 字节正好落在 'é' 的首字节前，边界合法
    assert!(state.truncated);
    assert_eq!(String::from_utf8(state.output.clone()).unwrap(), "éllo");
    // 再进 1 字节 → 又要砍 1 字节，这次会落在 'é' 中间，必须继续砍到边界
    state.push(b"!", 5);
    assert_eq!(String::from_utf8(state.output.clone()).unwrap(), "llo!");
}

#[tokio::test]
async fn fs_read_and_write_round_trip_with_windowing() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("nested").join("note.txt");
    let path_str = path.to_string_lossy().to_string();
    fs_write_text_file(
        &json!({"sessionId": "s", "path": path_str, "content": "one\ntwo\nthree\n"}),
    )
    .await
    .unwrap();
    let full = fs_read_text_file(&json!({"sessionId": "s", "path": path_str}))
        .await
        .unwrap();
    assert_eq!(full["content"], "one\ntwo\nthree\n");
    let window =
        fs_read_text_file(&json!({"sessionId": "s", "path": path_str, "line": 2, "limit": 1}))
            .await
            .unwrap();
    assert_eq!(window["content"], "two\n");
    // 覆盖写：临时文件不残留
    fs_write_text_file(&json!({"sessionId": "s", "path": path_str, "content": "x"}))
        .await
        .unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "x");
    assert_eq!(
        std::fs::read_dir(path.parent().unwrap()).unwrap().count(),
        1
    );
    // 相对路径拒绝
    let err = fs_read_text_file(&json!({"path": "relative.txt"}))
        .await
        .unwrap_err();
    assert_eq!(err["code"], JSONRPC_INVALID_PARAMS);
}

#[tokio::test]
async fn terminal_lifecycle_captures_output_and_exit() {
    let manager = AcpTerminalManager::default();
    let emitted = Arc::new(std::sync::Mutex::new(Vec::<Value>::new()));
    let sink = emitted.clone();
    let emitter: TerminalEmitter = Arc::new(move |payload| sink.lock().unwrap().push(payload));
    let cwd = std::env::temp_dir();
    #[cfg(windows)]
    let params = json!({"sessionId": "s", "command": "cmd", "args": ["/C", "echo hello"], "outputByteLimit": 4096});
    #[cfg(not(windows))]
    let params = json!({"sessionId": "s", "command": "sh", "args": ["-c", "echo hello"], "outputByteLimit": 4096});

    let created = manager.create(&params, &cwd, emitter).await.unwrap();
    let terminal_id = created["terminalId"].as_str().unwrap().to_string();
    let exit = manager
        .wait_for_exit(&json!({"terminalId": terminal_id}))
        .await
        .unwrap();
    assert_eq!(exit["exitCode"], 0);
    let output = manager
        .output(&json!({"terminalId": terminal_id}))
        .await
        .unwrap();
    assert!(output["output"].as_str().unwrap().contains("hello"));
    assert_eq!(output["truncated"], false);
    assert_eq!(output["exitStatus"]["exitCode"], 0);

    // emitter 至少收到一次带 exitStatus 的最终快照
    tokio::time::sleep(Duration::from_millis(250)).await;
    assert!(emitted
        .lock()
        .unwrap()
        .iter()
        .any(|p| p["terminalId"] == terminal_id && p.get("exitStatus").is_some()));

    manager
        .release(&json!({"terminalId": terminal_id}))
        .await
        .unwrap();
    let err = manager
        .output(&json!({"terminalId": terminal_id}))
        .await
        .unwrap_err();
    assert_eq!(err["code"], JSONRPC_INVALID_PARAMS);
}
