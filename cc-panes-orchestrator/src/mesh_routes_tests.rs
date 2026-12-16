use super::*;

#[test]
fn mesh_error_codes_map_to_status() {
    assert_eq!(status_for_code("BOT_NOT_FOUND"), StatusCode::NOT_FOUND);
    assert_eq!(status_for_code("BOT_REMOTE_DENIED"), StatusCode::FORBIDDEN);
    assert_eq!(
        status_for_code("BOT_REMOTE_POLICY_UNENFORCEABLE"),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        status_for_code("MESH_HOPS_EXCEEDED"),
        StatusCode::BAD_REQUEST
    );
    assert_eq!(status_for_code("MESH_LOOP_DETECTED"), StatusCode::CONFLICT);
    assert_eq!(status_for_code("MESH_BUSY"), StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(
        status_for_code("MESH_PEER_UNREACHABLE"),
        StatusCode::BAD_GATEWAY
    );
}
