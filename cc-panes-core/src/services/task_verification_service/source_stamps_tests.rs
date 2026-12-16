use super::*;

fn repository() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let git = |args: &[&str]| assert!(git_command(root).args(args).status().unwrap().success());
    git(&["init", "-q"]);
    fs::create_dir(root.join("src")).unwrap();
    fs::write(root.join("src/main.rs"), "original").unwrap();
    fs::write(root.join(".gitignore"), "target/\n").unwrap();
    git(&["add", "."]);
    dir
}

fn compare_after(action: impl FnOnce(&Path)) -> Comparison {
    let dir = repository();
    let before = SourceStamps::capture(dir.path()).unwrap();
    action(dir.path());
    before.compare(&SourceStamps::capture(dir.path()).unwrap())
}

#[test]
fn ignored_build_output_is_not_a_source_change() {
    assert_eq!(compare_after(|_| {}), Comparison::Unchanged);
    assert_eq!(
        compare_after(|root| {
            fs::create_dir_all(root.join("target/debug")).unwrap();
            fs::write(root.join("target/debug/out.o"), "built").unwrap();
        }),
        Comparison::Unchanged
    );
}

#[test]
fn an_edit_is_seen_even_after_its_content_and_mtime_are_restored() {
    assert_eq!(
        compare_after(|root| {
            let path = root.join("src/main.rs");
            let modified = fs::metadata(&path).unwrap().modified().unwrap();
            fs::write(&path, "temporary").unwrap();
            fs::write(&path, "original").unwrap();
            let file = fs::File::options().write(true).open(&path).unwrap();
            file.set_modified(modified).unwrap();
        }),
        Comparison::Changed
    );
}

#[test]
fn new_source_and_ref_updates_are_changes() {
    assert_eq!(
        compare_after(|root| fs::write(root.join("src/new.rs"), "new").unwrap()),
        Comparison::Changed
    );
    assert_eq!(
        compare_after(|root| fs::write(root.join(".git/refs/heads/other"), "x").unwrap()),
        Comparison::Changed
    );
}

#[test]
fn a_source_file_created_and_removed_again_cannot_be_ruled_out() {
    assert_eq!(
        compare_after(|root| {
            fs::write(root.join("src/temporary.rs"), "x").unwrap();
            fs::remove_file(root.join("src/temporary.rs")).unwrap();
        }),
        Comparison::Inconclusive
    );
}
