use super::*;

#[test]
fn native_windows_keeps_path_verbatim() {
    // 原生 Windows daemon：不翻译，保持 C:\... 原样。
    assert_eq!(
        normalize_host_path(r"C:\Users\x\.cc-panes", false),
        PathBuf::from(r"C:\Users\x\.cc-panes")
    );
}

#[test]
fn under_wsl_translates_to_mnt() {
    // WSL 内 daemon：Windows 路径翻译成 /mnt/c/...。
    assert_eq!(
        normalize_host_path(r"C:\Users\x\.cc-panes", true),
        PathBuf::from("/mnt/c/Users/x/.cc-panes")
    );
}

#[test]
fn under_wsl_non_windows_path_kept() {
    // WSL 内已是 posix 路径：保持原样。
    assert_eq!(
        normalize_host_path("/home/x/.cc-panes", true),
        PathBuf::from("/home/x/.cc-panes")
    );
}
