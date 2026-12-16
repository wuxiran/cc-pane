use super::*;

#[test]
fn copy_entries_are_ours_only_while_contents_match() {
    let temp = tempfile::tempdir().unwrap();
    let copy = temp.path().join("copy");
    fs::create_dir_all(&copy).unwrap();
    fs::write(copy.join("SKILL.md"), "body").unwrap();
    let entry = LinkedEntry::Copy {
        source: temp.path().join("src"),
        fingerprint: fingerprint(&copy),
    };
    assert!(is_ours(&entry, &copy));
    fs::write(copy.join("SKILL.md"), "edited by the user").unwrap();
    assert!(!is_ours(&entry, &copy));
    fs::write(copy.join("SKILL.md"), "body").unwrap();
    fs::write(copy.join("notes.md"), "added by the user").unwrap();
    assert!(!is_ours(&entry, &copy));
    fs::remove_file(copy.join("notes.md")).unwrap();
    remove_entry(&entry, &copy).unwrap();
    assert!(!copy.exists());
}

#[test]
fn unsafe_names_are_rejected() {
    for bad in ["", ".hidden", "a/b", "a\\b", "x*", "has space", "!neg"] {
        assert!(!is_safe_name(bad), "{bad}");
    }
    assert!(is_safe_name("ccpanes-plan_v2.1"));
}
