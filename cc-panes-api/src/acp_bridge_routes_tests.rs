use super::*;

#[test]
fn origin_header_is_validated() {
    let mut headers = HeaderMap::new();
    assert_eq!(request_origin(&headers), "mobile");
    headers.insert(ORIGIN_HEADER, "device:Wu's iPhone".parse().unwrap());
    assert_eq!(request_origin(&headers), "device:Wu's iPhone");
    let encoded = urlencoding::encode("device:吴的 iPhone").into_owned();
    headers.insert(ORIGIN_HEADER, encoded.parse().unwrap());
    assert_eq!(request_origin(&headers), "device:吴的 iPhone");
    headers.insert(ORIGIN_HEADER, "desktop".parse().unwrap());
    assert_eq!(
        request_origin(&headers),
        "mobile",
        "cannot impersonate desktop"
    );
    headers.insert(ORIGIN_HEADER, "device:".parse().unwrap());
    assert_eq!(request_origin(&headers), "mobile");
}

#[test]
fn cwd_must_be_an_existing_absolute_directory() {
    let dir = std::env::temp_dir();
    assert!(validate_cwd(&dir.to_string_lossy()).is_ok());
    assert_eq!(
        validate_cwd("relative/dir").unwrap_err().code(),
        Some("ACP_CWD_INVALID")
    );
    let missing = dir.join(format!("missing-{}", uuid::Uuid::new_v4()));
    assert!(validate_cwd(&missing.to_string_lossy()).is_err());
}

#[test]
fn error_codes_map_to_http_status() {
    assert_eq!(
        status_for_code("ACP_SESSION_NOT_FOUND"),
        StatusCode::NOT_FOUND
    );
    assert_eq!(status_for_code("ACP_CWD_INVALID"), StatusCode::BAD_REQUEST);
    assert_eq!(
        status_for_code("HOST_STOPPING"),
        StatusCode::SERVICE_UNAVAILABLE
    );
    assert_eq!(
        status_for_code("ACP_TURN_IN_PROGRESS"),
        StatusCode::CONFLICT
    );
    assert_eq!(
        status_for_code("ACP_ERROR"),
        StatusCode::INTERNAL_SERVER_ERROR
    );
}

#[test]
fn explicit_profile_overrides_the_resumed_one() {
    let body = |profile: Option<&str>| CreateChatBody {
        engine_id: "claude".into(),
        cwd: "/w".into(),
        resume_acp_session_id: None,
        auto_approve_kinds: None,
        launch_profile_id: profile.map(str::to_string),
    };
    assert!(!body(None).uses_launch_profile(None));
    assert!(body(None).uses_launch_profile(Some("old")));
    assert!(body(Some("new")).uses_launch_profile(None));
    assert!(!body(Some("")).uses_launch_profile(Some("old")));
    // 旧版手机不带这个字段。
    let legacy: CreateChatBody =
        serde_json::from_value(json!({"engineId":"claude","cwd":"/w"})).unwrap();
    assert_eq!(legacy.launch_profile_id, None);
}
