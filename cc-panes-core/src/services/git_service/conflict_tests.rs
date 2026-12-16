use super::GitService;

/// `ls-files -u --eol -z` 解析：mode/sha/stage + eolinfo 二进制判定 + path（含 TAB 容忍）。
#[test]
fn parse_unmerged_extracts_stages_and_binary_flag() {
    let blob = "100644 aaa 1\ti/lf    w/lf    attr/                 \ttext.txt\0\
                    100644 bbb 2\ti/-text w/-text attr/-text            \tbin.dat\0\
                    100644 ccc 3\ti/lf    w/lf    attr/                 \tweird\tname.txt\0";
    let parsed = GitService::parse_ls_files_unmerged(blob.as_bytes());
    assert_eq!(parsed.len(), 3);
    assert_eq!(parsed[0].path, "text.txt");
    assert_eq!(parsed[0].stage, 1);
    assert_eq!(parsed[0].blob, "aaa");
    assert_eq!(parsed[0].mode, "100644");
    assert!(!parsed[0].binary);
    assert!(parsed[1].binary, "i/-text must be flagged binary");
    assert_eq!(parsed[1].path, "bin.dat");
    // 路径内含 TAB：第 3 段起以 TAB 重连。
    assert_eq!(parsed[2].path, "weird\tname.txt");
}

#[test]
fn parse_unmerged_skips_malformed_records() {
    // `concat!` 拼接避免 `\0` 紧跟数字被解析成八进制转义。
    let blob = concat!("\0\0not-a-record\0", "100644 aaa\0");
    let parsed = GitService::parse_ls_files_unmerged(blob.as_bytes());
    assert!(parsed.is_empty(), "records without stage/path are skipped");
}

/// add/add（无 base）：聚合后 stage 仅含 ours/theirs，升序。
#[test]
fn group_handles_add_add_without_base() {
    let raw = vec![
        super::RawStage {
            path: "f.txt".into(),
            stage: 2,
            blob: "o".into(),
            mode: "100644".into(),
            binary: false,
        },
        super::RawStage {
            path: "f.txt".into(),
            stage: 3,
            blob: "t".into(),
            mode: "100644".into(),
            binary: false,
        },
    ];
    let files = GitService::group_conflict_files(&raw, std::path::Path::new("/repo"));
    assert_eq!(files.len(), 1);
    let stages = &files[0].stages;
    assert_eq!(stages.len(), 2);
    assert_eq!(stages[0].stage, 2);
    assert_eq!(stages[1].stage, 3);
    assert!(!files[0].is_binary);
}

/// 任一 stage 二进制 → 文件标记二进制。
#[test]
fn group_marks_binary_if_any_stage_binary() {
    let raw = vec![
        super::RawStage {
            path: "f".into(),
            stage: 2,
            blob: "o".into(),
            mode: "100644".into(),
            binary: false,
        },
        super::RawStage {
            path: "f".into(),
            stage: 3,
            blob: "t".into(),
            mode: "100644".into(),
            binary: true,
        },
    ];
    let files = GitService::group_conflict_files(&raw, std::path::Path::new("/repo"));
    assert!(files[0].is_binary);
}
