use super::is_app_url;
use tauri::Url;

fn allowed(url: &str, dev: Option<&str>) -> bool {
    let dev = dev.map(|dev| Url::parse(dev).unwrap());
    is_app_url(&Url::parse(url).unwrap(), dev.as_ref())
}

#[test]
fn app_pages_and_embedded_frames_load() {
    for url in [
        "tauri://localhost/index.html",
        "http://tauri.localhost/",
        "https://tauri.localhost/index.html?mode=popup",
        "about:blank",
        "about:srcdoc",
        "blob:tauri://localhost/5f0c",
        "http://ccplugin.localhost/x",
    ] {
        assert!(allowed(url, None), "{url}");
    }
}

#[test]
fn other_sites_are_blocked() {
    for url in [
        "https://evil.example/",
        "http://tauri.localhost.evil.example/",
        "https://tauri.localhost@evil.example/",
        "http://localhost:14200/",
        "file:///etc/passwd",
        "data:text/html,hi",
    ] {
        assert!(!allowed(url, None), "{url}");
    }
}

#[test]
fn dev_server_is_allowed_only_on_its_own_origin() {
    let dev = Some("http://localhost:14200/");
    assert!(allowed("http://localhost:14200/index.html", dev));
    assert!(!allowed("http://localhost:3000/", dev));
}
