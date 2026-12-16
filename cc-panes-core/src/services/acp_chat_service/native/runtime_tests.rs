use super::*;
#[test]
fn a_paginated_empty_page_never_proves_background_commands_are_finished() {
    assert!(background_list_is_idle(
        &json!({"data":[],"nextCursor":null})
    ));
    assert!(!background_list_is_idle(
        &json!({"data":[],"nextCursor":"more"})
    ));
    assert!(!background_list_is_idle(
        &json!({"data":[{"id":"running"}]})
    ));
    assert!(!background_list_is_idle(&json!({})));
}
