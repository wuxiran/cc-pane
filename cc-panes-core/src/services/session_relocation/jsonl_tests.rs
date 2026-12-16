use super::*;

fn top_cwd(_: &Value) -> Vec<FieldPath<'static>> {
    vec![&["cwd"]]
}

#[test]
fn rewrites_only_matching_prefix_and_keeps_other_bytes() {
    let text = concat!(
        "{\"z\":1,\"cwd\":\"/old/proj\",\"message\":{\"text\":\"/old/proj/a.rs\"}}\n",
        "{\"cwd\":\"/old/proj/sub\"}\r\n",
        "{\"cwd\":\"/old/project-other\"}\n",
        "\n",
        "{\"cwd\":\"/elsewhere\"}"
    );
    let out = rewrite_jsonl(text, "/old/proj", "/new/p", top_cwd).unwrap();
    assert_eq!(out.changed, 2);
    assert_eq!(
        out.text,
        concat!(
            "{\"z\":1,\"cwd\":\"/new/p\",\"message\":{\"text\":\"/old/proj/a.rs\"}}\n",
            "{\"cwd\":\"/new/p/sub\"}\r\n",
            "{\"cwd\":\"/old/project-other\"}\n",
            "\n",
            "{\"cwd\":\"/elsewhere\"}"
        )
    );
}

#[test]
fn nested_duplicate_falls_back_to_reserialize_top_level_only() {
    let text = "{\"cwd\":\"/old\",\"tool\":{\"cwd\":\"/old\"}}\n";
    let out = rewrite_jsonl(text, "/old", "/new", top_cwd).unwrap();
    let value: Value = serde_json::from_str(out.text.trim()).unwrap();
    assert_eq!(value["cwd"], "/new");
    assert_eq!(value["tool"]["cwd"], "/old");
}

#[test]
fn invalid_line_reports_line_number() {
    assert_eq!(
        rewrite_jsonl("{\"cwd\":\"/old\"}\nnot json\n", "/old", "/new", top_cwd).err(),
        Some(2)
    );
}
