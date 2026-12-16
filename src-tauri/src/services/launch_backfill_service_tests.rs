use super::derive_project_name;

#[test]
fn derive_project_name_handles_posix_and_windows() {
    assert_eq!(
        derive_project_name("/mnt/i/emergency-enterprise-project"),
        "emergency-enterprise-project"
    );
    assert_eq!(derive_project_name("I:\\vms-workspace"), "vms-workspace");
    assert_eq!(derive_project_name("/home/dev/repo/"), "repo"); // 尾斜杠
    assert_eq!(derive_project_name("D:\\a\\b\\c"), "c");
    assert_eq!(derive_project_name("singlename"), "singlename"); // 无分隔符兜底
}
