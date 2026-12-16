use super::{resolve_send_path, sender_label};

#[test]
fn relative_paths_resolve_against_project() {
    assert_eq!(resolve_send_path("/abs/a.pdf", Some("/p")), "/abs/a.pdf");
    // Path::join 在 Windows 用 `\` 连接：期望值按平台拼
    assert_eq!(
        resolve_send_path(" out/r.pdf ", Some("/p")),
        std::path::Path::new("/p")
            .join("out/r.pdf")
            .to_string_lossy()
    );
    assert_eq!(resolve_send_path("r.pdf", None), "r.pdf");
    let home = dirs::home_dir().unwrap();
    assert_eq!(
        resolve_send_path("~/x.txt", None),
        home.join("x.txt").to_string_lossy()
    );
}

#[test]
fn sender_label_prefers_cli_and_project() {
    assert_eq!(
        sender_label(Some("claude"), Some("cc-pane")),
        "Claude Code · cc-pane"
    );
    assert_eq!(sender_label(Some("codex"), None), "Codex");
    assert_eq!(sender_label(Some("gemini"), None), "Gemini CLI");
    assert_eq!(sender_label(Some("opencode"), None), "OpenCode");
    // 以前只认上面四个，其余直接显示裸 id；现在取产品名，未登记的仍原样显示
    assert_eq!(sender_label(Some("omp"), Some("p")), "Oh My Pi · p");
    assert_eq!(sender_label(Some("custom"), None), "custom");
    assert_eq!(sender_label(None, Some("p")), "Agent · p");
    assert_eq!(sender_label(Some(" "), Some(" ")), "Agent");
}
