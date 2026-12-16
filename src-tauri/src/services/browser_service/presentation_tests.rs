use super::*;
#[test]
fn presentation_metadata_distinguishes_embedding_from_both_detached_modes() {
    assert_eq!(
        BrowserPresentation::default().mode,
        BrowserWindowMode::Embedded
    );
    for (mode, name) in [
        (BrowserWindowMode::Embedded, "embedded"),
        (BrowserWindowMode::Mini, "mini"),
        (BrowserWindowMode::Window, "window"),
    ] {
        assert_eq!(serde_json::to_value(mode).unwrap(), name);
        assert_eq!(
            serde_json::from_value::<BrowserWindowMode>(serde_json::json!(name)).unwrap(),
            mode
        );
    }
}

#[test]
fn responsive_geometry_rejects_unbounded_allocation() {
    assert!(BrowserViewportRequest {
        width: 1440.0,
        height: 1000.0,
        scale: 0.57
    }
    .validate()
    .is_ok());
    for request in [
        BrowserViewportRequest {
            width: f64::NAN,
            height: 1000.0,
            scale: 1.0,
        },
        BrowserViewportRequest {
            width: 9999.0,
            height: 1000.0,
            scale: 1.0,
        },
        BrowserViewportRequest {
            width: 3840.0,
            height: 2160.0,
            scale: 2.0,
        },
        BrowserViewportRequest {
            width: 1440.0,
            height: 1000.0,
            scale: 0.0,
        },
    ] {
        assert!(request.validate().is_err());
    }
}
