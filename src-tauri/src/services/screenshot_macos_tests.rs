use super::*;
use std::os::unix::process::ExitStatusExt;
use std::process::ExitStatus;

fn output(code: i32, stderr: &str) -> Output {
    Output {
        status: ExitStatus::from_raw(code << 8),
        stdout: Vec::new(),
        stderr: stderr.as_bytes().to_vec(),
    }
}

#[test]
fn granted_permission_does_not_request_access_again() {
    assert!(screen_capture_permitted(
        || true,
        || panic!("must not request")
    ));
}

#[test]
fn missing_permission_requests_access_once_and_respects_the_result() {
    for granted in [true, false] {
        let requests = std::cell::Cell::new(0);
        let permitted = screen_capture_permitted(
            || false,
            || {
                requests.set(requests.get() + 1);
                granted
            },
        );
        assert_eq!(permitted, granted);
        assert_eq!(requests.get(), 1);
    }
}

#[test]
fn permission_denial_never_launches_capture_or_creates_files() {
    let temp = tempfile::tempdir().unwrap();
    let directory = temp.path().join("screenshots");
    let result = capture_region_with(&directory, 0, false, |_| panic!("must not launch"));
    assert!(result.unwrap_err().to_string().contains("Screen Recording"));
    assert!(!directory.exists());
}

#[test]
fn escape_is_cancelled_without_an_error_and_removes_temporary_files() {
    let temp = tempfile::tempdir().unwrap();
    for status in [0, 1] {
        let result = capture_region_with(temp.path(), 0, true, |_| Ok(output(status, "")));
        assert!(result.unwrap().is_none());
        assert_eq!(std::fs::read_dir(temp.path()).unwrap().count(), 0);
    }
}

#[test]
fn native_failure_is_not_mistaken_for_cancel() {
    let temp = tempfile::tempdir().unwrap();
    let result = capture_region_with(temp.path(), 0, true, |_| {
        Ok(output(1, "could not create image from display"))
    });
    assert!(result
        .unwrap_err()
        .to_string()
        .contains("could not create image"));
    assert_eq!(std::fs::read_dir(temp.path()).unwrap().count(), 0);
}

#[test]
fn captured_png_keeps_native_pixels_and_encoding() {
    let temp = tempfile::tempdir().unwrap();
    let mut original = Vec::new();
    let result = capture_region_with(temp.path(), 0, true, |path| {
        image::RgbaImage::new(8, 4).save(path).unwrap();
        original = std::fs::read(path).unwrap();
        Ok(output(0, ""))
    })
    .unwrap()
    .unwrap();
    assert_eq!((result.width, result.height), (8, 4));
    assert_eq!(std::fs::read(&result.file_path).unwrap(), original);
    assert_eq!(std::fs::read_dir(temp.path()).unwrap().count(), 1);
}

#[test]
fn invalid_capture_is_cleaned_without_publishing_a_screenshot() {
    let temp = tempfile::tempdir().unwrap();
    let result = capture_region_with(temp.path(), 0, true, |path| {
        std::fs::write(path, b"invalid png").unwrap();
        Ok(output(0, ""))
    });
    assert!(result.is_err());
    assert_eq!(std::fs::read_dir(temp.path()).unwrap().count(), 0);
}

#[test]
fn hidden_and_minimized_windows_are_never_hidden_or_restored() {
    for (visible, minimized, expected) in [
        (false, false, false),
        (false, true, false),
        (true, true, false),
        (true, false, true),
    ] {
        assert_eq!(
            WindowSnapshot {
                visible,
                minimized,
                focused: false
            }
            .needs_hiding(),
            expected
        );
    }
}

#[test]
fn session_drop_releases_capture_lock_during_unwind() {
    static CAPTURING: AtomicBool = AtomicBool::new(true);
    let result = std::panic::catch_unwind(|| {
        let _session = CaptureSession {
            restore: None,
            capturing: &CAPTURING,
        };
        panic!("injected worker panic");
    });
    assert!(result.is_err());
    assert!(!CAPTURING.load(Ordering::SeqCst));
}
