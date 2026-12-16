use super::*;

fn empty_status() -> FeishuStatus {
    FeishuStatus {
        npm_found: true,
        installed: true,
        version: None,
        configured: false,
        app_id: None,
        brand: None,
        identity: None,
        skills_installed: vec![],
        skills_total: SKILL_NAMES.len(),
        job: None,
    }
}

#[test]
fn parses_version_line() {
    assert_eq!(
        parse_version("lark-cli version 1.0.100\n").as_deref(),
        Some("1.0.100")
    );
    assert_eq!(parse_version("garbage"), None);
}

#[test]
fn auth_status_not_configured_and_logged_in() {
    let mut status = empty_status();
    apply_auth_status(
        &mut status,
        r#"{"ok":false,"error":{"type":"config","subtype":"not_configured"}}"#,
    );
    assert!(!status.configured);
    assert_eq!(status.identity, None);

    let mut status = empty_status();
    apply_auth_status(
        &mut status,
        r#"{"appId":"cli_a1","brand":"feishu","identity":"user","identities":{}}"#,
    );
    assert!(status.configured);
    assert_eq!(status.app_id.as_deref(), Some("cli_a1"));
    assert_eq!(status.identity.as_deref(), Some("user"));
}

#[test]
fn extracts_authorization_url() {
    assert_eq!(
        extract_url("  https://open.feishu.cn/page/cli?user_code=AB&from=cli").as_deref(),
        Some("https://open.feishu.cn/page/cli?user_code=AB&from=cli")
    );
    assert_eq!(
        extract_url("打开链接：https://accounts.feishu.cn/x?code=1。").as_deref(),
        Some("https://accounts.feishu.cn/x?code=1")
    );
    assert_eq!(extract_url("等待配置应用..."), None);
}

#[test]
fn skill_entries_point_at_official_repo() {
    let entry = skill_entry("lark-im");
    assert_eq!(entry.repo.as_deref(), Some("larksuite/cli"));
    assert_eq!(entry.path.as_deref(), Some("skills/lark-im"));
    assert_eq!(entry.repo_skill_leaf(), "lark-im");
    assert!(SKILL_NAMES.contains(&"lark-shared"));
}

#[test]
fn only_one_job_at_a_time() {
    with_job(|slot| *slot = None);
    let cancel = begin("install", 0).unwrap();
    assert!(begin("login", 0).is_err());
    finish(Err("boom".into()), &cancel);
    assert_eq!(current_job().unwrap().stage, "error");
    let cancel = begin("login", 0).unwrap();
    cancel.store(true, Ordering::SeqCst);
    finish(Err("cancelled".into()), &cancel);
    assert_eq!(current_job().unwrap().stage, "cancelled");
    with_job(|slot| *slot = None);
}
