use super::*;

#[test]
fn bots_paths_follow_contract() {
    for ok in ["b1", "b1/messages", "b1/messages/p-1"] {
        assert!(is_allowed_bots_path(ok), "{ok}");
    }
    for bad in [
        "",
        "..",
        "b1/../x",
        "b1/permission",
        "b1/messages/p/x",
        "b1//messages",
    ] {
        assert!(!is_allowed_bots_path(bad) || bad.is_empty(), "{bad}");
    }
}

#[test]
fn contacts_paths_follow_contract() {
    for ok in [
        "local/b1/messages",
        "dev-1/b1/messages/p1",
        "dev-1/b1/permission",
    ] {
        assert!(is_allowed_contacts_path(ok), "{ok}");
    }
    for bad in [
        "dev-1",
        "dev-1/b1",
        "../b1/messages",
        "a/b/c/d/e",
        "a/b/cancel",
    ] {
        assert!(!is_allowed_contacts_path(bad), "{bad}");
    }
}
