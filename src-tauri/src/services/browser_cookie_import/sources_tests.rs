use super::*;

#[test]
fn browser_parses_local_state_profiles() {
    let json = r#"{"profile":{"info_cache":{
            "Profile 10":{"name":"Ten"},
            "Profile 2":{"name":"Work"},
            "Default":{"name":"Personal"},
            "../evil":{"name":"x"},
            "Profile 3":{"name":""}
        }}}"#;
    let profiles = parse_profiles(json);
    let ids: Vec<_> = profiles.iter().map(|p| p.id.as_str()).collect();
    assert_eq!(ids, ["Default", "Profile 2", "Profile 3", "Profile 10"]);
    assert_eq!(profiles[0].name, "Personal");
    assert_eq!(profiles[2].name, "Profile 3");
    assert!(parse_profiles("not json").is_empty());
    assert!(parse_profiles("{}").is_empty());
}

#[test]
fn browser_profile_dir_validation() {
    assert!(is_safe_profile_dir("Profile 2"));
    assert!(!is_safe_profile_dir(".."));
    assert!(!is_safe_profile_dir("a/b"));
    assert!(!is_safe_profile_dir(""));
}

#[test]
fn browser_table_has_chrome() {
    let chrome = find_browser("chrome").unwrap();
    assert_eq!(chrome.keychain_service, "Chrome Safe Storage");
    assert!(find_browser("firefox").is_none());
}
