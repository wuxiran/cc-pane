use super::GitService;
use std::path::Path;

/// NUL 分隔的 porcelain 输入 → 忽略项绝对路径，跳过非 `!!` 条目与畸形项。
#[test]
fn parse_extracts_ignored_and_skips_others() {
    let root = Path::new("/repo");
    // `!! build/`（目录，带尾斜杠）、`!! secret.env`（文件），外加非忽略的
    // ` M tracked.txt`、`?? new.txt`，以及一个畸形短条目。
    let bytes: Vec<u8> = [
        "!! build/",
        "!! secret.env",
        " M tracked.txt",
        "?? new.txt",
        "!",
    ]
    .join("\0")
    .into_bytes();
    let mut bytes = bytes;
    bytes.push(0);

    let parsed = GitService::parse_ignored_paths_z(&bytes, root);
    // 目录尾斜杠被裁掉，文件原样；非忽略/畸形项被跳过。
    // 期望值与实现同源（repo_root.join），避免对平台分隔符做硬编码猜测。
    let expect = |relative: &str| root.join(relative).to_string_lossy().to_string();
    assert_eq!(parsed, vec![expect("build"), expect("secret.env")]);
}

#[test]
fn parse_empty_input_yields_no_paths() {
    assert!(GitService::parse_ignored_paths_z(&[], Path::new("/repo")).is_empty());
}
