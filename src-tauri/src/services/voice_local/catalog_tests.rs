use super::*;

#[test]
fn every_desktop_platform_has_an_engine() {
    for (os, arch) in [
        ("macos", "aarch64"),
        ("macos", "x86_64"),
        ("windows", "x86_64"),
        ("windows", "aarch64"),
        ("linux", "x86_64"),
        ("linux", "aarch64"),
    ] {
        let archive = engine_archive_for(os, arch).expect("engine for platform");
        assert_eq!(archive.sha256.len(), 64);
        assert!(archive.url().ends_with(".tar.bz2"));
    }
    assert!(engine_archive_for("freebsd", "x86_64").is_none());
}

#[test]
fn default_model_is_in_catalog() {
    assert!(find_model(DEFAULT_LOCAL_MODEL).is_some());
    assert!(find_model("nope").is_none());
    for model in LOCAL_MODELS {
        assert_eq!(model.archive.sha256.len(), 64);
    }
}
