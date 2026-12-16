use super::*;

#[test]
fn paths_follow_contract() {
    for ok in ["", "a-1", "a-1/enabled", "a-1/run", "a-1/runs"] {
        assert!(is_allowed_path(ok), "{ok}");
    }
    for bad in ["..", "a-1/delete", "a-1/runs/x", "a/../../mcp-full", "a-1/"] {
        assert!(!is_allowed_path(bad), "{bad}");
    }
}
