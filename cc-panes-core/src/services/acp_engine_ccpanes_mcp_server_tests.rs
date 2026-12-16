use super::ccpanes_mcp_server;

#[test]
fn chat_mcp_url_names_the_calling_chat() {
    let server = ccpanes_mcp_server(4000, "tok", "tab-1 /x");
    assert_eq!(
        server["url"],
        "http://127.0.0.1:4000/mcp?token=tok&acpChatId=tab-1%20%2Fx"
    );
    let anonymous = ccpanes_mcp_server(4000, "tok", "  ");
    assert_eq!(anonymous["url"], "http://127.0.0.1:4000/mcp?token=tok");
}
