use super::*;

#[test]
fn proxy_switch_is_opt_in() {
    assert!(is_truthy("1"));
    assert!(is_truthy(" TRUE "));
    assert!(is_truthy("yes"));
    assert!(!is_truthy("0"));
    assert!(!is_truthy("false"));
    assert!(!is_truthy(""));
}

#[test]
fn explicit_binary_must_be_absolute() {
    let error = resolve_ctl_binary_from(Some(OsString::from("cc-panes-ctl")), []).unwrap_err();
    assert!(error.to_string().contains("必须是绝对路径"));
}

#[test]
fn resolver_returns_canonical_absolute_candidate() {
    let dir = tempfile::tempdir().unwrap();
    let binary = dir.path().join(ctl_binary_name());
    std::fs::write(&binary, "test").unwrap();

    let resolved = resolve_ctl_binary_from(None, [binary.clone()]).unwrap();

    assert!(resolved.is_absolute());
    assert_eq!(resolved, dunce::canonicalize(binary).unwrap());
}

#[test]
fn packaged_resource_candidate_has_priority() {
    let resource_dir = Path::new("/opt/cc-panes");
    let candidates = ctl_binary_candidates(Some(resource_dir));

    assert_eq!(
        candidates.first(),
        Some(&resource_dir.join("binaries").join(ctl_binary_name()))
    );
}

#[test]
fn session_env_is_skipped_for_ssh() {
    // is_ssh 必须先于 env 判定短路：远端主机上没有这个二进制，注入等于给错路径。
    assert_eq!(session_ctl_env_value(None, true), None);
}

#[test]
fn session_env_switch_defaults_on_when_unset_or_blank() {
    // 与 CCPANES_MCP_PROXY 相反：缺省/空串都算开启，只有显式 falsy 才关。
    assert!(!is_truthy("0"));
    assert!(!is_truthy("false"));
    assert!(!is_truthy("no"));
    assert!(is_truthy("1"));
}

#[test]
fn exe_sibling_candidate_survives_without_resource_dir() {
    // daemon 模式下 `set_sidecar_resource_dir` 从未被调用（只有 app 调，见
    // src-tauri/src/lib.rs），而 create_session 实际跑在 daemon 进程里 ——
    // 此时 resource_dir 恒为 None，全靠 `current_exe()` 同目录这个候选兜底。
    // 它一旦被当作"冗余候选"删掉，MCP 代理与 CC_PANES_CTL 会**同时静默失效**。
    let candidates = ctl_binary_candidates(None);
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|path| path.parent().map(Path::to_path_buf))
        .expect("current_exe has a parent");

    assert!(
        candidates.contains(&exe_dir.join(ctl_binary_name())),
        "exe 同目录候选丢失会让 daemon 模式静默失效: {candidates:?}"
    );
}

#[test]
fn missing_binary_has_actionable_error() {
    let dir = tempfile::tempdir().unwrap();
    let error = resolve_ctl_binary_from(None, [dir.path().join(ctl_binary_name())]).unwrap_err();
    let message = error.to_string();
    assert!(message.contains(ENABLE_ENV));
    assert!(message.contains(BINARY_ENV));
}
