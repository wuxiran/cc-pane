use super::*;
use std::time::{Duration, SystemTime};

const PROJ: &str = "-Users-me-proj";

fn account_projects(home: &Path, id: &str) -> PathBuf {
    home.join(".rec/claude/accounts")
        .join(id)
        .join("config/projects")
}

fn write(path: &Path, content: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
}

fn setup() -> tempfile::TempDir {
    let home = tempfile::tempdir().unwrap();
    fs::create_dir_all(account_projects(home.path(), "old")).unwrap();
    fs::create_dir_all(account_projects(home.path(), "new")).unwrap();
    write(&home.path().join(".rec/claude/current"), "new\n");
    home
}

#[test]
fn copies_transcript_and_subagents_to_current_account() {
    let home = setup();
    let old = account_projects(home.path(), "old").join(PROJ);
    write(&old.join("abc-1.jsonl"), "old-chat");
    write(&old.join("abc-1/subagents/a.jsonl"), "sub");

    let out = prepare_claude_relaunch_in(home.path(), &["abc-1".to_string()]);
    assert_eq!(out.account_id.as_deref(), Some("new"));
    assert_eq!(out.results[0].status, TranscriptMigrationStatus::Copied);

    let new = account_projects(home.path(), "new").join(PROJ);
    assert_eq!(
        fs::read_to_string(new.join("abc-1.jsonl")).unwrap(),
        "old-chat"
    );
    assert_eq!(
        fs::read_to_string(new.join("abc-1/subagents/a.jsonl")).unwrap(),
        "sub"
    );
    // 原件保留
    assert!(old.join("abc-1.jsonl").is_file());
}

#[test]
fn already_present_only_in_target() {
    let home = setup();
    write(
        &account_projects(home.path(), "new")
            .join(PROJ)
            .join("abc-2.jsonl"),
        "x",
    );
    let out = prepare_claude_relaunch_in(home.path(), &["abc-2".to_string()]);
    assert_eq!(
        out.results[0].status,
        TranscriptMigrationStatus::AlreadyPresent
    );
}

#[test]
fn does_not_overwrite_newer_target() {
    let home = setup();
    let src = account_projects(home.path(), "old")
        .join(PROJ)
        .join("abc-3.jsonl");
    let dst = account_projects(home.path(), "new")
        .join(PROJ)
        .join("abc-3.jsonl");
    write(&src, "old");
    write(&dst, "newer");
    let past = SystemTime::now() - Duration::from_secs(3600);
    fs::File::options()
        .write(true)
        .open(&src)
        .unwrap()
        .set_modified(past)
        .unwrap();

    let out = prepare_claude_relaunch_in(home.path(), &["abc-3".to_string()]);
    assert_eq!(
        out.results[0].status,
        TranscriptMigrationStatus::AlreadyPresent
    );
    assert_eq!(fs::read_to_string(dst).unwrap(), "newer");
}

#[test]
fn not_found_and_invalid_ids() {
    let home = setup();
    let out =
        prepare_claude_relaunch_in(home.path(), &["missing".to_string(), "../etc".to_string()]);
    assert_eq!(out.results[0].status, TranscriptMigrationStatus::NotFound);
    assert_eq!(out.results[1].status, TranscriptMigrationStatus::InvalidId);
}

#[test]
fn no_rec_installed_skips_migration() {
    let home = tempfile::tempdir().unwrap();
    let out = prepare_claude_relaunch_in(home.path(), &["abc".to_string()]);
    assert!(out.account_id.is_none());
    assert!(out.results.is_empty());
}
