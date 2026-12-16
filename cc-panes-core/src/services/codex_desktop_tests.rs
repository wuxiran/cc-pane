use super::*;

#[test]
fn existing_thread_navigation_survives_deleted_workspace_but_never_drops_prompt() {
    for prompt in [None, Some("")] {
        assert_eq!(
            codex_chat_url("/missing", Some("thr_abc-123"), prompt).unwrap(),
            "codex://threads/thr_abc-123"
        );
    }
    for prompt in ["Run this task", " ", "\n"] {
        assert_eq!(
            codex_chat_url("/missing", Some("thr_abc-123"), Some(prompt))
                .unwrap_err()
                .code(),
            Some("CODEX_DESKTOP_APPEND_UNSUPPORTED")
        );
    }
}

#[test]
fn rejects_routes_and_query_injection_in_thread_ids() {
    for id in [
        "",
        "new",
        "../settings",
        "id?prompt=run",
        "id#fragment",
        "id/foo",
        " id",
        "id\n",
    ] {
        assert!(codex_chat_url("/", Some(id), None).is_err(), "{id:?}");
    }
}

#[test]
fn new_chat_round_trips_workspace_and_draft_without_inventing_send_parameter() {
    let temp = tempfile::tempdir().unwrap();
    let folder = temp.path().join("工作 # & project");
    std::fs::create_dir(&folder).unwrap();
    let draft = "Review #1 & 你好\npath=/other?send=true";
    let url =
        Url::parse(&codex_chat_url(folder.to_str().unwrap(), None, Some(draft)).unwrap()).unwrap();
    assert_eq!(url.scheme(), "codex");
    assert_eq!(url.host_str(), Some("new"));
    assert!(url.fragment().is_none());
    let pairs: std::collections::HashMap<_, _> = url.query_pairs().into_owned().collect();
    assert_eq!(pairs.len(), 2);
    assert_eq!(pairs["prompt"], draft);
    assert_eq!(
        pairs["path"],
        dunce::canonicalize(folder).unwrap().to_str().unwrap()
    );
}

#[test]
fn draft_limit_counts_utf8_bytes_and_never_truncates() {
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path().to_str().unwrap();
    let at_limit = "a".repeat(MAX_DESKTOP_PROMPT_BYTES);
    assert!(codex_chat_url(cwd, None, Some(&at_limit)).is_ok());
    for prompt in [
        "a".repeat(MAX_DESKTOP_PROMPT_BYTES + 1),
        "中".repeat(MAX_DESKTOP_PROMPT_BYTES / 3 + 1),
    ] {
        assert_eq!(
            codex_chat_url(cwd, None, Some(&prompt)).unwrap_err().code(),
            Some("CODEX_DESKTOP_PROMPT_TOO_LARGE")
        );
    }
}

#[test]
fn rejects_nonlocal_or_missing_workspace() {
    for cwd in [
        ".",
        "ssh://host/project",
        "https://example.com",
        "/missing-ccpanes-codex-workspace",
    ] {
        assert!(codex_chat_url(cwd, None, None).is_err());
    }
    let file = tempfile::NamedTempFile::new().unwrap();
    assert!(codex_chat_url(file.path().to_str().unwrap(), None, None).is_err());
}
