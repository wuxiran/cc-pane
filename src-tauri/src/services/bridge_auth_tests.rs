use super::*;
use axum::body::Body;

fn request(token: &str) -> Request {
    Request::builder()
        .header("authorization", format!("Bearer {token}"))
        .header(ORIGIN_HEADER, "device%3AMac")
        .body(Body::empty())
        .unwrap()
}

#[test]
fn only_the_bridge_token_may_declare_an_origin() {
    let creds = BridgeCredentials::new("session".into(), "bridge".into());
    let mut proxied = request("bridge");
    assert!(creds.authorize(&mut proxied));
    assert!(proxied.headers().get(ORIGIN_HEADER).is_some());

    let mut session = request("session");
    assert!(creds.authorize(&mut session));
    assert!(
        session.headers().get(ORIGIN_HEADER).is_none(),
        "a CLI session cannot claim to be a paired device"
    );
    assert_eq!(
        crate::services::acp_bridge_routes::request_origin(session.headers()),
        "mobile"
    );

    assert!(!creds.authorize(&mut request("nope")));
}

#[test]
fn empty_bridge_token_never_matches() {
    let creds = BridgeCredentials::new("session".into(), "".into());
    let mut empty = Request::builder()
        .header("authorization", "Bearer ")
        .body(Body::empty())
        .unwrap();
    assert!(!creds.authorize(&mut empty));
}
