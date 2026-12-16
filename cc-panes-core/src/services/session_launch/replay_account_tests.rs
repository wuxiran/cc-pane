use super::*;
use crate::repository::{Database, HistoryRepository};
use std::sync::Arc;

fn history_with(
    provider_id: Option<&str>,
    provider_account_id: Option<&str>,
) -> LaunchHistoryService {
    // 表在 `Database::new` 里建好；SQLite 句柄已打开，临时目录随后删掉不影响读写。
    let dir = tempfile::tempdir().expect("tempdir");
    let db = Arc::new(Database::new(dir.path().join("history.db")).expect("db"));
    let service = LaunchHistoryService::new(Arc::new(HistoryRepository::new(db)));
    let id = service
        .add(
            "launch",
            "project",
            "/repo",
            "claude",
            "local",
            None,
            None,
            None,
            None,
            provider_id,
            provider_account_id,
            None,
            None,
            None,
            None,
        )
        .expect("add history");
    service
        .update_session_id(id, "conversation")
        .expect("bind resume id");
    service
}

fn replay(
    history: &LaunchHistoryService,
    selection: LaunchProviderSelection,
    provider_id: Option<&str>,
    provider_account_id: Option<&str>,
) -> (Option<String>, Option<String>) {
    let mut provider_id = provider_id.map(str::to_string);
    let mut provider_account_id = provider_account_id.map(str::to_string);
    replay_recorded_account(
        history,
        Some("conversation"),
        selection,
        &mut provider_id,
        &mut provider_account_id,
    );
    (provider_id, provider_account_id)
}

#[test]
fn resume_puts_the_recorded_provider_and_account_back_into_the_request() {
    let history = history_with(Some("provider-a"), Some("work"));
    assert_eq!(
        replay(&history, LaunchProviderSelection::Inherit, None, None),
        (Some("provider-a".into()), Some("work".into()))
    );
    // 调用方点名了同一个供应商：只补账号
    assert_eq!(
        replay(
            &history,
            LaunchProviderSelection::Explicit,
            Some("provider-a"),
            None
        ),
        (Some("provider-a".into()), Some("work".into()))
    );
}

#[test]
fn resume_returns_to_the_originally_inherited_provider_and_its_default_account() {
    // 当时供应商是继承来的，历史里记的是解析后的那一家；各家都有个叫 default 的密钥账号，
    // 不带上供应商就会被套到后来换上的默认供应商头上。
    let history = history_with(Some("provider-a"), Some("default"));
    assert_eq!(
        replay(&history, LaunchProviderSelection::Inherit, None, None),
        (Some("provider-a".into()), Some("default".into()))
    );
}

#[test]
fn legacy_rows_without_a_provider_only_restore_the_account() {
    let history = history_with(None, Some("work"));
    assert_eq!(
        replay(&history, LaunchProviderSelection::Inherit, None, None),
        (None, Some("work".into()))
    );
}

#[test]
fn caller_choices_are_never_overridden_by_history() {
    let history = history_with(Some("provider-a"), Some("work"));
    // 点了名账号
    assert_eq!(
        replay(
            &history,
            LaunchProviderSelection::Inherit,
            None,
            Some("personal")
        ),
        (None, Some("personal".into()))
    );
    // 换了供应商：账号 id 不能跨供应商套用
    assert_eq!(
        replay(
            &history,
            LaunchProviderSelection::Explicit,
            Some("provider-b"),
            None
        ),
        (Some("provider-b".into()), None)
    );
    // 原生启动
    assert_eq!(
        replay(&history, LaunchProviderSelection::None, None, None),
        (None, None)
    );
}

#[test]
fn rows_without_a_recorded_account_and_unknown_sessions_leave_the_request_alone() {
    let legacy = history_with(Some("provider-a"), None);
    assert_eq!(
        replay(&legacy, LaunchProviderSelection::Inherit, None, None),
        (None, None)
    );

    let history = history_with(Some("provider-a"), Some("work"));
    let (mut provider_id, mut account_id) = (None, None);
    replay_recorded_account(
        &history,
        Some("someone-elses-conversation"),
        LaunchProviderSelection::Inherit,
        &mut provider_id,
        &mut account_id,
    );
    assert_eq!((provider_id, account_id), (None, None));
}
