use super::*;

#[test]
fn edits_are_unique_and_keep_crlf() {
    assert_eq!(
        replace_text("a\nb\n", "a\nb", "c", false).unwrap(),
        ("c\n".into(), 1)
    );
    assert_eq!(
        replace_text("a\r\nb\r\n", "a\nb", "x\ny", false).unwrap().0,
        "x\r\ny\r\n"
    );
    assert_eq!(
        replace_text("a\r\n", "a", "x\ny", false).unwrap().0,
        "x\r\ny\r\n"
    );
    assert!(replace_text("aa", "a", "b", false).is_err());
    assert_eq!(
        replace_text("aa", "a", "b", true).unwrap(),
        ("bb".into(), 2)
    );
    assert!(replace_text("a", "z", "b", false).is_err());
    assert!(replace_text("a", "", "b", false).is_err());
}

#[test]
fn read_output_is_numbered_and_says_when_it_is_partial() {
    assert_eq!(numbered("a\nb\n", 1, 10), "1\ta\n2\tb\n");
    assert_eq!(numbered("a\nb\nc\n", 2, 1), "2\tb\n[lines 2-2 of 3]");
    assert_eq!(numbered("", 1, 10), "[empty file]");
    let long = "x".repeat(1000).repeat(1) + "\n";
    let text = numbered(&long.repeat(200), 1, 2000);
    assert!(text.len() < MAX_READ_OUTPUT + 2000);
    assert!(text.contains(" of 200]"));
}

#[test]
fn powershell_text_never_contains_the_original_quotes() {
    let quoted = ps_text("’; Remove-Item x; '");
    assert!(!quoted.contains("Remove-Item"));
}

#[test]
fn only_side_effect_free_tools_are_marked_read_only() {
    let root = RemoteRoot::new("/srv").unwrap();
    let tools = definitions(&root);
    let read_only: Vec<&str> = tools
        .as_array()
        .unwrap()
        .iter()
        .filter(|tool| tool["annotations"]["readOnlyHint"] == true)
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    assert_eq!(read_only, ["read", "list", "find", "search", "job"]);
}
