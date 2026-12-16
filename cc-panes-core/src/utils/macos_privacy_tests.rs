use super::*;
use std::io::{Error, ErrorKind};

#[test]
fn permission_denied_means_denied_and_first_conclusive_wins() {
    let probes = [
        Err(Error::from(ErrorKind::NotFound)),
        Err(Error::from(ErrorKind::PermissionDenied)),
        Ok(()),
    ];
    assert_eq!(first_conclusive(probes), FullDiskAccess::Denied);
    assert_eq!(first_conclusive([Ok(())]), FullDiskAccess::Granted);
}

#[test]
fn inconclusive_probes_yield_unknown() {
    let probes = [
        Err(Error::from(ErrorKind::NotFound)),
        Err(Error::other("io")),
    ];
    assert_eq!(first_conclusive(probes), FullDiskAccess::Unknown);
}

#[test]
fn status_serializes_camel_case() {
    let status = MacPrivacyStatus {
        full_disk_access: FullDiskAccess::Denied,
    };
    assert_eq!(
        serde_json::to_string(&status).unwrap(),
        r#"{"fullDiskAccess":"denied"}"#
    );
}

#[cfg(target_os = "macos")]
#[test]
fn spawned_child_inherits_our_responsibility() {
    let mut child = std::process::Command::new("/bin/sleep")
        .arg("5")
        .spawn()
        .unwrap();
    let mine = responsible_pid(std::process::id());
    let theirs = responsible_pid(child.id());
    let _ = child.kill();
    let _ = child.wait();
    assert!(mine.is_some());
    assert_eq!(mine, theirs);
    assert!(!responsibility_differs_from_self(std::process::id()));
}
