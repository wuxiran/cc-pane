use super::*;

#[test]
fn unicode_title_suffix_does_not_panic_the_pty_reader() {
    let prefix = "01a09b49-b073-7e81-b372-8db9a";
    for code in ["0", "2"] {
        for suffix in ["…", "处理中", "🦀"] {
            for terminator in ["\x07", "\x1b\\"] {
                let title = format!("\x1b]{code};Working {prefix}{suffix}{terminator}");
                assert_eq!(
                    extract_last_title_uuid_prefix(&title),
                    Some(prefix.to_string())
                );
            }
        }
    }
}

#[test]
fn unicode_title_before_another_title_keeps_the_latest_identity() {
    let prefix = "01a09b49-b073-7e81-b372-8db9a";
    let data = format!("\x1b]2;处理中\x07\x1b]0;{prefix}…\x07text");
    assert_eq!(
        extract_last_title_uuid_prefix(&data),
        Some(prefix.to_string())
    );
}
use crate::events::EventEmitter;
use serde_json::Value;
use std::sync::Mutex;
use std::time::{Duration, SystemTime};

#[derive(Default)]
struct RecordingEmitter {
    events: Mutex<Vec<(String, Value)>>,
}

impl EventEmitter for RecordingEmitter {
    fn emit(&self, event: &str, payload: Value) -> anyhow::Result<()> {
        self.events
            .lock()
            .expect("events lock")
            .push((event.to_string(), payload));
        Ok(())
    }
}

#[test]
fn extracts_truncated_uuid_prefix_from_osc_title() {
    let data = "noise\u{1b}]0;019eb24f-f78f-7c63-baba-b70f8...\u{7}more";
    assert_eq!(
        extract_last_title_uuid_prefix(data).as_deref(),
        Some("019eb24f-f78f-7c63-baba-b70f8")
    );
}

#[test]
fn extracts_codex_v0145_observed_title_sample() {
    let data = "\u{1b}]0;tmp | 019f9057-c7cf-7f73-9fa9-44ae2...\u{7}";
    assert_eq!(
        extract_last_title_uuid_prefix(data).as_deref(),
        Some("019f9057-c7cf-7f73-9fa9-44ae2")
    );
}

#[test]
fn takes_the_last_title_when_thread_rotates() {
    let data = "\u{1b}]0;019eb24f-1f0f-72f1-8fe0-c3f6a...\u{7}x\u{1b}]2;⠇ proj 019eb24f-f78f-7c63-baba-b70f8...\u{1b}\\";
    assert_eq!(
        extract_last_title_uuid_prefix(data).as_deref(),
        Some("019eb24f-f78f-7c63-baba-b70f8")
    );
}

#[test]
fn ignores_titles_without_uuid() {
    let data = "\u{1b}]0;⠇ ccpanes-osc-test\u{7}";
    assert_eq!(extract_last_title_uuid_prefix(data), None);
}

#[test]
fn unterminated_sequence_returns_none_until_completed() {
    let data = "\u{1b}]0;019eb24f-f78f-7c63-baba";
    assert_eq!(extract_last_title_uuid_prefix(data), None);
}

#[test]
fn full_uuid_in_title_is_accepted() {
    let data = "\u{1b}]2;019eb24f-f78f-7c63-baba-b70f8aabbccd\u{7}";
    assert_eq!(
        extract_last_title_uuid_prefix(data).as_deref(),
        Some("019eb24f-f78f-7c63-baba-b70f8aabbccd")
    );
}

#[test]
fn rejects_non_uuid_hex_runs() {
    assert!(!is_uuid_shaped("deadbeefdeadbeefdeadbeef"));
    assert!(is_uuid_shaped("019eb24f-f78f-7c63-baba-b70f8"));
    assert!(is_uuid_shaped("019eb24f-f78f-7c63-baba-b70f8aabbccd"));
    assert!(!is_uuid_shaped("019eb24f-f78f-7c63"));
}

#[test]
fn extracts_full_id_from_rollout_filename() {
    let name = "rollout-2026-06-11T00-13-10-019eb24f-f78f-7c63-baba-b70f8aabbccd.jsonl";
    assert_eq!(
        extract_full_id_from_filename(name, "019eb24f-f78f-7c63-baba-b70f8").as_deref(),
        Some("019eb24f-f78f-7c63-baba-b70f8aabbccd")
    );
    assert_eq!(
        extract_full_id_from_filename(name, "019eb24f-aaaa").as_deref(),
        None
    );
}

#[test]
fn codex_rollout_exists_rejects_malformed_id_shapes() {
    // 长度/形状非法的 id 直接判定不存在，不触发任何文件/WSL 查询（确定性）。
    assert_eq!(codex_rollout_exists("abc", Some("Ubuntu")), Some(false));
    assert_eq!(
        codex_rollout_exists("not-a-uuid-at-all-xxxxxxxxxxxxxxxxxxxx", None),
        Some(false)
    );
    // 完整长度但破折号位置不对 → 形状非法。
    assert_eq!(
        codex_rollout_exists("019eb24ff78f7c63babab70f8aabbccd0000ab", Some("Ubuntu")),
        Some(false)
    );
}

/// 会话在某个登录账号的 `CODEX_HOME` 里也算存在；捕获 resume id 时按会话自己的目录找。
#[test]
fn rollouts_are_found_in_login_account_homes() {
    let temp = tempfile::tempdir().unwrap();
    let account_home = temp.path().join("codex-acct");
    let day = account_home
        .join("sessions")
        .join("2026")
        .join("11")
        .join("21");
    std::fs::create_dir_all(&day).unwrap();
    let id = "019ef31c-0000-7000-8000-00000000abcd";
    std::fs::write(
        day.join(format!("rollout-2026-11-21T10-00-00-{id}.jsonl")),
        "{}\n",
    )
    .unwrap();

    assert_eq!(
        codex_sessions_root_for(Some(&account_home)).unwrap(),
        account_home.join("sessions")
    );
    assert_eq!(
        resolve_full_id_local("019ef31c-0000-7000-8000", Some(&account_home)).unwrap(),
        Some(id.to_string())
    );
    assert_eq!(
        codex_rollout_exists_in(id, None, std::slice::from_ref(&account_home)),
        Some(true)
    );
    // 另一个账号目录里没有它。
    let other_home = temp.path().join("codex-other");
    std::fs::create_dir_all(other_home.join("sessions")).unwrap();
    assert_eq!(resolve_full_id_local(id, Some(&other_home)).unwrap(), None);
}

#[test]
fn codex_sessions_root_prefers_explicit_codex_home() {
    let root = codex_sessions_root_from(
        Some(PathBuf::from("/custom/codex-home")),
        Some(PathBuf::from("/home/tester")),
    )
    .expect("sessions root");
    assert_eq!(root, PathBuf::from("/custom/codex-home/sessions"));
}

#[test]
fn rollout_scan_matches_launch_time_and_session_meta_cwd() {
    let temp = tempfile::tempdir().expect("tempdir");
    let sessions = temp.path().join("sessions/2026/07/24");
    std::fs::create_dir_all(&sessions).expect("sessions dir");
    let id = "019f9057-c7cf-7f73-9fa9-44ae21234567";
    let rollout = sessions.join(format!("rollout-2026-07-24T12-00-00-{id}.jsonl"));
    std::fs::write(
        &rollout,
        format!(
            "{{\"type\":\"session_meta\",\"payload\":{{\"id\":\"{id}\",\"cwd\":\"/work/target\"}}}}\n"
        ),
    )
    .expect("rollout");

    let found = find_rollout_for_cwd(
        &temp.path().join("sessions"),
        &["/work/target".to_string()],
        SystemTime::now() - Duration::from_secs(2),
    )
    .expect("scan");

    assert_eq!(found.as_deref(), Some(id));
}

#[test]
fn resume_downgrade_emits_frontend_warning_event() {
    let emitter = Arc::new(RecordingEmitter::default());
    emit_resume_downgrade_warning(
        &(emitter.clone() as Arc<dyn EventEmitter>),
        "pty-1",
        "019f9057-c7cf-7f73-9fa9-44ae21234567",
        "wsl",
    );

    let events = emitter.events.lock().expect("events lock");
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].0, EV::TERMINAL_LAUNCH_WARNING);
    assert_eq!(events[0].1["kind"], "codexResumeTargetMissing");
    assert_eq!(events[0].1["sessionId"], "pty-1");
}
