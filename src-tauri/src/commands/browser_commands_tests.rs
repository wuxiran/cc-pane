/// 事件名走共享常量（`orchestrator_service::ports::events`），不在这里另写字面量；
/// 常量的值本身由 `ports_tests` 锁住，发出去的名字逐字节不变。
#[test]
fn open_browser_tab_emits_through_the_shared_event_constants() {
    let source = include_str!("browser_commands.rs");
    let start = source
        .find("pub fn open_browser_tab(")
        .expect("open_browser_tab");
    let body = &source[start..];
    let body = &body[..body.find("\n}\n").expect("fn end")];
    assert!(
        body.contains("emit_to(events::MAIN_WINDOW, events::OPEN_BROWSER_TAB,"),
        "{body}"
    );
    assert!(!body.contains("\"orchestrator-"), "{body}");
    assert_eq!(
        super::events::OPEN_BROWSER_TAB,
        "orchestrator-open-browser-tab"
    );
    assert_eq!(super::events::MAIN_WINDOW, "main");
}
