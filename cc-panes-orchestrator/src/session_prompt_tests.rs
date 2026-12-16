use super::*;

// ── extract_last_prompt 分发 ──

#[test]
fn extract_last_prompt_returns_none_for_unknown_cli_tool() {
    let result = extract_last_prompt("gemini", None, None, "C:/proj", "sid");
    assert_eq!(result, Ok(None));
}

#[tokio::test]
async fn probe_waits_for_the_transcript_row_and_trusts_its_label() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("projects").join("p").join("s.jsonl");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let turn = |id: &str| HookInfo {
        prompt_id: Some(id.to_string()),
        transcript_path: Some(path.to_string_lossy().into_owned()),
        ..Default::default()
    };
    for (id, kind, human) in [("a", "human", true), ("b", "from-the-future", false)] {
        let probe = PromptOriginProbe::from_hook_turn(&turn(id)).unwrap();
        let waiting = tokio::spawn(probe.is_human());
        tokio::time::sleep(Duration::from_millis(80)).await;
        let row = serde_json::json!({
            "type": "user", "promptId": id, "origin": {"kind": kind},
            "message": {"content": "words"}
        });
        let mut content = std::fs::read_to_string(&path).unwrap_or_default();
        content.push_str(&format!("{row}\n"));
        std::fs::write(&path, content).unwrap();
        assert_eq!(waiting.await.unwrap(), human, "{kind}");
    }
    // 没有线索就不等
    assert_eq!(
        PromptOriginProbe::from_hook_turn(&HookInfo::default()),
        None
    );
}
