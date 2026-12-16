use super::{absolute_path, resolve_device};
use std::path::Path;

#[test]
fn relative_paths_join_cwd() {
    assert_eq!(
        absolute_path("/a/b.txt", Path::new("/cwd")),
        Path::new("/a/b.txt")
    );
    assert_eq!(
        absolute_path(" out/r.pdf", Path::new("/cwd")),
        Path::new("/cwd/out/r.pdf")
    );
}

#[test]
fn device_resolves_by_id_then_name() {
    let devices = vec![
        ("id-1".to_string(), "Wu iPhone".to_string()),
        ("id-2".to_string(), "Pixel".to_string()),
        ("id-3".to_string(), "pixel".to_string()),
    ];
    assert_eq!(resolve_device(&devices, "id-2").unwrap(), "id-2");
    assert_eq!(resolve_device(&devices, "wu iphone").unwrap(), "id-1");
    assert!(resolve_device(&devices, "PIXEL").is_err(), "ambiguous");
    assert!(resolve_device(&devices, "nope").is_err());
}
