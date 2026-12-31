use super::*;
use std::time::{Duration, SystemTime};

const PROJ: &str = "-Users-me-proj";

fn account_projects(home: &Path, id: &str) -> PathBuf {
    home.join("accounts").join(id).join("config/projects")
}

fn prepare(home: &Path, ids: &[&str]) -> PrepareClaudeRelaunchResult {
    let settings =
        account_dirs::claude_settings(&["~/accounts/*/config"], Some("~/accounts/current"));
    let ids: Vec<String> = ids.iter().map(|id| id.to_string()).collect();
    prepare_claude_relaunch_in(&settings, home, &ids)
}

fn write(path: &Path, content: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
}

fn setup() -> tempfile::TempDir {
    let home = tempfile::tempdir().unwrap();
    fs::create_dir_all(account_projects(home.path(), "old")).unwrap();
    fs::create_dir_all(account_projects(home.path(), "new")).unwrap();
    write(&home.path().join("accounts/current"), "new\n");
    home
}

#[test]
fn copies_transcript_and_subagents_to_current_account() {
    let home = setup();
    let old = account_projects(home.path(), "old").join(PROJ);
    write(&old.join("abc-1.jsonl"), "old-chat");
    write(&old.join("abc-1/subagents/a.jsonl"), "sub");

    let out = prepare(home.path(), &["abc-1"]);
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
    let out = prepare(home.path(), &["abc-2"]);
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

    let out = prepare(home.path(), &["abc-3"]);
    assert_eq!(
        out.results[0].status,
        TranscriptMigrationStatus::AlreadyPresent
    );
    assert_eq!(fs::read_to_string(dst).unwrap(), "newer");
}

#[test]
fn not_found_and_invalid_ids() {
    let home = setup();
    let out = prepare(home.path(), &["missing", "../etc"]);
    assert_eq!(out.results[0].status, TranscriptMigrationStatus::NotFound);
    assert_eq!(out.results[1].status, TranscriptMigrationStatus::InvalidId);
}

#[test]
fn without_a_configured_current_account_nothing_is_copied() {
    let home = setup();
    let old = account_projects(home.path(), "old").join(PROJ);
    write(&old.join("abc.jsonl"), "x");
    for settings in [
        AccountDirSettings::default(),
        account_dirs::claude_settings(&["~/accounts/*/config"], None),
    ] {
        let out = prepare_claude_relaunch_in(&settings, home.path(), &["abc".to_string()]);
        assert!(out.account_id.is_none());
        assert!(out.results.is_empty());
    }
    assert!(!account_projects(home.path(), "new").join(PROJ).exists());
}

mod ensure_resume {
    use super::*;

    const ID: &str = "ea343acd-086c-403c-bf1c-ffe1f323e03e";

    fn transcript(config: &Path, proj: &str) -> PathBuf {
        config
            .join("projects")
            .join(proj)
            .join(format!("{ID}.jsonl"))
    }

    fn age(path: &Path, secs_ago: u64) {
        let time = SystemTime::now() - Duration::from_secs(secs_ago);
        fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(time)
            .unwrap();
    }

    /// 实测场景：会话建在账号目录里，启动器换成读 `~/.claude` 的之后 resume。
    #[test]
    fn copies_from_hint_when_target_lacks_it() {
        let home = tempfile::tempdir().unwrap();
        let account = home.path().join("accounts/org/config");
        let source = transcript(&account, PROJ);
        write(&source, "{\"a\":1}\n");
        write(&source.with_file_name(ID).join("subagents/x.jsonl"), "{}\n");
        let target = home.path().join(".claude");

        let out = ensure_resume_transcript(ID, &target, Some(&source), &[]);

        assert_eq!(out.status, TranscriptMigrationStatus::Copied);
        assert_eq!(
            fs::read_to_string(transcript(&target, PROJ)).unwrap(),
            "{\"a\":1}\n"
        );
        assert!(target
            .join("projects")
            .join(PROJ)
            .join(ID)
            .join("subagents/x.jsonl")
            .is_file());
        assert!(source.is_file(), "copy, never move");
    }

    #[test]
    fn finds_source_in_lookup_roots_without_hint() {
        let home = tempfile::tempdir().unwrap();
        let other = home.path().join("other");
        write(&transcript(&other, PROJ), "x\n");
        let target = home.path().join(".claude");

        let out = ensure_resume_transcript(ID, &target, None, &[other.join("projects")]);

        assert_eq!(out.status, TranscriptMigrationStatus::Copied);
        assert!(transcript(&target, PROJ).is_file());
    }

    #[test]
    fn keeps_target_when_it_is_newest() {
        let home = tempfile::tempdir().unwrap();
        let other = home.path().join("other");
        let source = transcript(&other, PROJ);
        write(&source, "old\n");
        age(&source, 3600);
        let target = home.path().join(".claude");
        write(&transcript(&target, PROJ), "new\n");

        let out = ensure_resume_transcript(ID, &target, Some(&source), &[]);

        assert_eq!(out.status, TranscriptMigrationStatus::AlreadyPresent);
        assert_eq!(
            fs::read_to_string(transcript(&target, PROJ)).unwrap(),
            "new\n"
        );
    }

    #[test]
    fn refreshes_stale_target_copy() {
        let home = tempfile::tempdir().unwrap();
        let other = home.path().join("other");
        let source = transcript(&other, PROJ);
        write(&source, "continued elsewhere\n");
        let target = home.path().join(".claude");
        let stale = transcript(&target, PROJ);
        write(&stale, "stale\n");
        age(&stale, 3600);

        let out = ensure_resume_transcript(ID, &target, Some(&source), &[]);

        assert_eq!(out.status, TranscriptMigrationStatus::Copied);
        assert_eq!(fs::read_to_string(&stale).unwrap(), "continued elsewhere\n");
        assert_eq!(backups(&stale), ["stale\n"], "diverged copy is kept");
    }

    #[test]
    fn plain_continuation_needs_no_backup() {
        let home = tempfile::tempdir().unwrap();
        let other = home.path().join("other");
        write(&transcript(&other, PROJ), "one\ntwo\n");
        let target = home.path().join(".claude");
        let stale = transcript(&target, PROJ);
        write(&stale, "one\n");
        age(&stale, 3600);

        ensure_resume_transcript(ID, &target, None, &[other.join("projects")]);

        assert_eq!(fs::read_to_string(&stale).unwrap(), "one\ntwo\n");
        assert!(backups(&stale).is_empty());
    }

    fn backups(path: &Path) -> Vec<String> {
        fs::read_dir(path.parent().unwrap())
            .unwrap()
            .flatten()
            .filter(|entry| entry.file_name().to_string_lossy().contains(".jsonl.bak-"))
            .map(|entry| fs::read_to_string(entry.path()).unwrap())
            .collect()
    }

    #[test]
    fn rejects_hint_with_wrong_shape() {
        let home = tempfile::tempdir().unwrap();
        // 文件名对得上，但不在 `projects/<项目>/` 下：不用。
        let bogus = home.path().join("secrets").join(format!("{ID}.jsonl"));
        write(&bogus, "x\n");
        let target = home.path().join(".claude");

        let out = ensure_resume_transcript(ID, &target, Some(&bogus), &[]);

        assert_eq!(out.status, TranscriptMigrationStatus::NotFound);
        assert!(!target.join("projects").exists());
    }

    #[test]
    fn not_found_and_invalid_id() {
        let home = tempfile::tempdir().unwrap();
        let target = home.path().join(".claude");
        assert_eq!(
            ensure_resume_transcript(ID, &target, None, &[]).status,
            TranscriptMigrationStatus::NotFound
        );
        assert_eq!(
            ensure_resume_transcript("../etc", &target, None, &[]).status,
            TranscriptMigrationStatus::InvalidId
        );
    }
}

#[test]
fn newest_transcript_prefers_the_latest_copy_and_rejects_bad_input() {
    let home = tempfile::tempdir().unwrap();
    let write = |root: &str, secs: u64| {
        let dir = home.path().join(root).join("projects").join("-repo");
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("abc.jsonl");
        fs::write(&file, root).unwrap();
        fs::File::options()
            .write(true)
            .open(&file)
            .unwrap()
            .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs))
            .unwrap();
        file
    };
    let old = write("a", 1_000);
    let new = write("b", 2_000);
    let roots = [home.path().join("a/projects")];

    // 索引给的那份更新：用它；反过来提示是旧的，也不能盖过更新的那份。
    assert_eq!(
        newest_transcript("abc", Some(&new), &roots),
        Some(new.clone())
    );
    let roots = [home.path().join("b/projects")];
    assert_eq!(newest_transcript("abc", Some(&old), &roots), Some(new));
    // 提示指向不存在的文件（hook 在首条消息前会报一个还没有的路径）时退回目录查找。
    let missing = home.path().join("c/projects/-repo/abc.jsonl");
    assert!(newest_transcript("abc", Some(&missing), &roots).is_some());
    assert_eq!(newest_transcript("../abc", None, &roots), None);
    assert_eq!(newest_transcript("nope", None, &roots), None);
}

/// 自定义启动程序自己换了配置目录：只有 hook 学到过它，续接时也要去那里找。
#[test]
fn lookup_roots_include_directories_learned_from_hooks() {
    use crate::repository::{Database, SessionIndexRepository};
    let home = tempfile::tempdir().unwrap();
    let learned = home.path().join("accounts/a/config/projects");
    fs::create_dir_all(learned.join("-repo")).unwrap();
    let transcript = learned.join("-repo/learned-abc.jsonl");
    fs::write(&transcript, "{}\n").unwrap();
    let repo = std::sync::Arc::new(SessionIndexRepository::new(std::sync::Arc::new(
        Database::new_in_memory().unwrap(),
    )));
    repo.learn_root("claude", learned.to_str().unwrap())
        .unwrap();
    repo.learn_root("codex", home.path().to_str().unwrap())
        .unwrap();
    crate::services::session_index_roots::register_learned_roots_source(&repo);

    let roots = lookup_projects_roots();
    assert!(!roots.contains(&home.path().to_path_buf()));
    assert_eq!(
        newest_transcript("learned-abc", None, &roots),
        Some(transcript)
    );
}
