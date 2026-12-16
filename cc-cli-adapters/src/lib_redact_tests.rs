use super::*;

#[test]
fn masks_token_values_case_insensitive() {
    assert_eq!(
        mask_token_values("http://127.0.0.1:9000/mcp?token=secret123&launchId=abc"),
        "http://127.0.0.1:9000/mcp?token=***&launchId=abc"
    );
    assert_eq!(
        mask_token_values("export CC_PANES_API_TOKEN='secret'"),
        "export CC_PANES_API_TOKEN='***'"
    );
    assert_eq!(
        mask_token_values("api_key=secret Authorization=Bearer another-secret"),
        "api_key=*** Authorization=***"
    );
    assert_eq!(
        mask_token_values("HEADER='X-Api-Key: secret'&auth=credential"),
        "HEADER='***'&auth=***"
    );
}

#[test]
fn truncates_long_prompt_args() {
    let prompt = "你".repeat(300);
    let redacted = redact_cli_text_for_log(&prompt);
    assert!(redacted.contains("<300 chars>"));
    assert!(redacted.chars().count() < 80);
}

#[test]
fn redacts_developer_instructions_entirely() {
    let arg = "developer_instructions=do something secret";
    assert_eq!(
        redact_cli_text_for_log(arg),
        "developer_instructions=<redacted 19 chars>"
    );
}

#[test]
fn keeps_short_plain_args() {
    assert_eq!(redact_cli_text_for_log("--resume"), "--resume");
    assert_eq!(redact_cli_text_for_log("read-only"), "read-only");
}
