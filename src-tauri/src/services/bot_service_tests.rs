use super::*;

#[test]
fn emit_changed_via_sends_null_bots_changed_once_and_ignores_errors() {
    let mut calls = Vec::new();
    emit_changed_via(|event, payload| {
        calls.push((event.to_string(), payload.clone()));
        Err::<(), _>("ignored")
    });
    // 测试进程里 webview 发送闸默认放行（只有 Windows 的 webview 崩溃恢复会关）。
    assert_eq!(calls, vec![("bots-changed".to_string(), Value::Null)]);
}
