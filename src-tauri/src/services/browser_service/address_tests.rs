use super::*;

#[test]
fn unloaded_page_falls_back_to_the_requested_address() {
    let page = Mutex::new(BrowserPageState {
        address: "http://192.0.2.1:8081/".into(),
        ..Default::default()
    });
    assert_eq!(or_requested(None, &page), "http://192.0.2.1:8081/");
    assert_eq!(
        or_requested(Some("https://example.com/a".into()), &page),
        "https://example.com/a"
    );
}

#[test]
fn title_is_the_host_or_a_generic_name() {
    assert_eq!(host("https://example.com/a?b=1"), "example.com");
    assert_eq!(host(""), "Browser");
    assert_eq!(host("about:blank"), "Browser");
}
