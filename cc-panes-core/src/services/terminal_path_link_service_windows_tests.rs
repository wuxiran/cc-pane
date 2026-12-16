use super::{
    has_invalid_windows_syntax, path_is_within, resolve_terminal_path_link, TerminalLinkContext,
};
use std::path::Path;

#[test]
fn containment_rejects_sibling_prefixes_and_other_drives() {
    let root = Path::new("C:\\repo");
    assert!(path_is_within(Path::new("c:\\repo\\src\\main.rs"), root));
    assert!(!path_is_within(Path::new("C:\\repo-other\\main.rs"), root));
    assert!(!path_is_within(Path::new("D:\\repo\\main.rs"), root));
}

#[test]
fn containment_supports_wsl_unc_roots_without_prefix_confusion() {
    let root = Path::new("\\\\wsl.localhost\\Ubuntu\\home\\dev\\repo");
    assert!(path_is_within(
        Path::new("\\\\wsl.localhost\\Ubuntu\\home\\dev\\repo\\src\\main.rs"),
        root,
    ));
    assert!(!path_is_within(
        Path::new("\\\\wsl.localhost\\Ubuntu\\home\\dev\\repo-other\\main.rs"),
        root,
    ));
}

#[test]
fn windows_syntax_allows_only_verbatim_drive_paths() {
    assert!(!has_invalid_windows_syntax(r"\\?\F:\repo\src\main.rs"));
    assert!(has_invalid_windows_syntax(r"\\?\UNC\server\share\main.rs"));
    assert!(has_invalid_windows_syntax(r"\\?\Volume{abc}\main.rs"));
    assert!(has_invalid_windows_syntax(r"\\.\C:\repo\main.rs"));
}

#[test]
fn resolves_verbatim_drive_path_inside_project() {
    let root = tempfile::tempdir().expect("project root");
    let target = root.path().join("target.txt");
    std::fs::write(&target, "ok").expect("target file");
    let context = TerminalLinkContext {
        project_path: root.path().to_string_lossy().to_string(),
        runtime_kind: "local".to_string(),
    };
    let raw_path = format!(r"\\?\{}", target.display());

    let resolved = resolve_terminal_path_link(&context, &raw_path).expect("resolve path");

    assert_eq!(resolved.kind, super::TerminalPathKind::File);
}
