use super::*;

fn write(root: &Path, relative: &str, content: &str) {
    let path = root.join(relative_to_native(relative));
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, content).unwrap();
}

#[test]
fn ignore_rules_cover_metadata_lockfiles_and_tool_dirs() {
    for ignored in [
        "skill.json",
        ".DS_Store",
        "sub/.DS_Store",
        "node_modules/x/index.js",
        "a/node_modules/b.js",
        ".venv/bin/python",
        "scripts/__pycache__/x.pyc",
        ".git/HEAD",
        "package-lock.json",
        "web/pnpm-lock.yaml",
        "yarn.lock",
        "bun.lockb",
        "uv.lock",
    ] {
        assert!(is_hash_ignored(ignored), "{ignored} should be ignored");
    }
    for kept in ["SKILL.md", "sub/skill.json", "scripts/run.py", "lock.md"] {
        assert!(!is_hash_ignored(kept), "{kept} should count");
    }
}

#[test]
fn tree_hash_is_stable_ignores_noise_and_detects_edits() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    write(root, "SKILL.md", "# x");
    write(root, "scripts/run.sh", "echo");
    let base = tree_hash(root).unwrap();

    write(root, "skill.json", "{}");
    write(root, ".DS_Store", "junk");
    write(root, "node_modules/dep/index.js", "x");
    write(root, "uv.lock", "x");
    assert_eq!(
        tree_hash(root).unwrap(),
        base,
        "ignored files must not count"
    );

    write(root, "scripts/run.sh", "echo changed");
    assert_ne!(tree_hash(root).unwrap(), base);

    // 同内容不同路径也算改动
    write(root, "scripts/run.sh", "echo");
    assert_eq!(tree_hash(root).unwrap(), base);
    std::fs::rename(root.join("scripts"), root.join("bin")).unwrap();
    assert_ne!(tree_hash(root).unwrap(), base);
}

#[test]
fn tree_hash_matches_documented_formula() {
    let tmp = tempfile::tempdir().unwrap();
    write(tmp.path(), "b.txt", "B");
    write(tmp.path(), "SKILL.md", "A");
    let expected = sha256_hex(
        format!(
            "SKILL.md\0{}\nb.txt\0{}\n",
            sha256_hex(b"A"),
            sha256_hex(b"B")
        )
        .as_bytes(),
    );
    assert_eq!(tree_hash(tmp.path()).unwrap(), expected);
}

#[test]
fn copy_skips_git_and_node_modules() {
    let tmp = tempfile::tempdir().unwrap();
    let src = tmp.path().join("src");
    write(&src, "SKILL.md", "x");
    write(&src, ".git/HEAD", "ref");
    write(&src, "node_modules/a.js", "x");
    write(&src, "refs/a.md", "x");
    let dst = tmp.path().join("dst");
    copy_dir_filtered(&src, &dst).unwrap();
    assert!(dst.join("SKILL.md").is_file());
    assert!(dst.join("refs/a.md").is_file());
    assert!(!dst.join(".git").exists());
    assert!(!dst.join("node_modules").exists());
    assert_eq!(dir_size(&dst).unwrap(), (2, 2));
}
