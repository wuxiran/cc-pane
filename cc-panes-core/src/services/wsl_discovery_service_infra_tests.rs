use super::is_infra_distro;

#[test]
fn infra_distros_are_recognized_case_insensitively() {
    assert!(is_infra_distro("docker-desktop"));
    assert!(is_infra_distro("docker-desktop-data"));
    assert!(is_infra_distro("Docker-Desktop-data"));
    assert!(is_infra_distro("rancher-desktop"));
    assert!(is_infra_distro("podman-machine-default"));
    assert!(is_infra_distro("  docker-desktop "));
    assert!(!is_infra_distro("Ubuntu"));
    assert!(!is_infra_distro("Ubuntu-24.04"));
    assert!(!is_infra_distro("Debian"));
    assert!(!is_infra_distro("mydocker"));
}
