//! Claude 每日用量统计默认目录与额外账号目录：换账号会复制会话，每条消息只能算一次。
use super::scan_roots::{collect_scan_roots, ScanOrigin};
use super::*;
use crate::models::provider::{AccountKind, Provider, ProviderAccount};
use crate::models::WslDistroState;
use crate::repository::{Database, HistoryRepository};
use crate::services::account_dirs::claude_settings;
use crate::services::cli_sessions::{store, RootContext};
use serde_json::json;
use std::fs;
use std::path::Path;

const A: &str = "accounts/a/config";
const B: &str = "accounts/b/config";
const MAIN: &str = "-repo/session.jsonl";

struct Fixture {
    _temp: tempfile::TempDir,
    home: PathBuf,
    service: UsageStatsService,
}

impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().to_path_buf();
        let db = Arc::new(Database::new_in_memory().unwrap());
        let history = Arc::new(LaunchHistoryService::new(Arc::new(HistoryRepository::new(
            db.clone(),
        ))));
        Self {
            service: UsageStatsService::new_with_isolated_scan_home(
                Arc::new(UsageStatsRepository::new(db)),
                history,
                home.clone(),
            ),
            _temp: temp,
            home,
        }
    }

    /// 逐段拼接：Windows 上目录遍历给出的是 `\\`，整串 join 会留下 `/`，记账用的路径就对不上。
    fn path(&self, config_dir: &str, relative: &str) -> PathBuf {
        [config_dir, "projects", relative]
            .iter()
            .flat_map(|part| part.split('/'))
            .fold(self.home.clone(), |path, segment| path.join(segment))
    }

    /// 写一份会话，`messages` 为（消息 id，token 数）；每条消息前有一次提问。
    fn write(&self, config_dir: &str, relative: &str, messages: &[(&str, u64)]) -> PathBuf {
        let body: String = messages.iter().map(|(id, n)| turn(id, *n)).collect();
        self.write_raw(config_dir, relative, &body)
    }

    fn write_raw(&self, config_dir: &str, relative: &str, body: &str) -> PathBuf {
        let path = self.path(config_dir, relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, body).unwrap();
        path
    }

    fn ctx(&self) -> RootContext {
        RootContext::for_home(&self.home)
            .with_extra_account_dirs(claude_settings(&["~/accounts/*/config"], None))
    }

    fn scan(&self, ctx: &RootContext) {
        self.service.scan_roots(collect_scan_roots(ctx, &[], false));
    }

    /// 扫两轮（第二轮不应改变任何数字），返回（token，提问数，会话数）。
    fn totals(&self, ctx: &RootContext) -> (u64, u64, u64) {
        let read = || {
            self.scan(ctx);
            let activity = self.service.query_usage_activity(7, 7, None).unwrap();
            let days = &activity.days;
            (
                days.iter().map(|day| day.tokens).sum(),
                days.iter().map(|day| day.turns).sum(),
                activity.session_count,
            )
        };
        let first = read();
        assert_eq!(first, read(), "rescan must not change the totals");
        first
    }

    fn total(&self) -> u64 {
        self.totals(&self.ctx()).0
    }
}

fn turn(id: &str, tokens: u64) -> String {
    // 固定到秒：`to_rfc3339()` 的小数位随纳秒值在 3/6/9 位之间变，Windows 时钟粒度 100ns，
    // 两次生成的长度常常不同，「换内容但保持文件大小」的测试就对不上。
    let now = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    format!(
        "{}\n{}\n",
        json!({"type":"user","uuid":format!("u-{id}"),"timestamp":now,"message":{"content":"hi"}}),
        json!({"type":"assistant","requestId":format!("r-{id}"),"timestamp":now,
            "message":{"id":id,"model":"m","usage":{"input_tokens":tokens,"output_tokens":0}}}),
    )
}

#[test]
fn every_account_directory_is_counted() {
    let f = Fixture::new();
    f.write(".claude", "-repo/one.jsonl", &[("m1", 100)]);
    f.write(A, "-repo/two.jsonl", &[("m2", 20)]);
    f.write(B, "-repo/three.jsonl", &[("m3", 3)]);
    assert_eq!(f.totals(&RootContext::for_home(&f.home)), (100, 1, 1));
    assert_eq!(f.totals(&f.ctx()), (123, 3, 3));
}

#[test]
fn copy_that_continues_in_the_new_account_is_counted_once() {
    let f = Fixture::new();
    f.write(A, MAIN, &[("m1", 100), ("m2", 10)]);
    f.write(B, MAIN, &[("m1", 100), ("m2", 10)]);
    assert_eq!(f.totals(&f.ctx()), (110, 2, 1));
    f.write(B, MAIN, &[("m1", 100), ("m2", 10), ("m3", 5)]);
    assert_eq!(f.totals(&f.ctx()), (115, 3, 1));
}

#[test]
fn copies_that_both_continue_keep_every_message() {
    let f = Fixture::new();
    f.write(".claude", MAIN, &[("m1", 100), ("only-default", 1)]);
    f.write(A, MAIN, &[("m1", 100), ("only-a", 20)]);
    f.write(B, MAIN, &[("m1", 100), ("only-b", 300), ("last-b", 4000)]);
    assert_eq!(f.totals(&f.ctx()), (4421, 5, 1));
}

/// 复制走的那一刻消息可能还没写完：同一条消息取写完的那份，与目录先后无关。
#[test]
fn partial_message_in_one_copy_does_not_win() {
    for (a, b) in [(7, 90), (90, 7)] {
        let f = Fixture::new();
        f.write(A, MAIN, &[("m1", a)]);
        f.write(B, MAIN, &[("m1", b)]);
        assert_eq!(f.total(), 90);
    }
}

#[test]
fn moving_a_session_away_and_back_changes_nothing() {
    let f = Fixture::new();
    let original = f.write(".claude", MAIN, &[("m1", 100)]);
    assert_eq!(f.total(), 100);
    let moved = f.path(A, MAIN);
    fs::create_dir_all(moved.parent().unwrap()).unwrap();
    fs::rename(&original, &moved).unwrap();
    assert_eq!(f.total(), 100);
    f.write(A, MAIN, &[("m1", 100), ("m2", 10)]);
    assert_eq!(f.total(), 110);
    fs::copy(&moved, &original).unwrap();
    assert_eq!(f.total(), 110);
    fs::remove_file(&moved).unwrap();
    f.write(".claude", MAIN, &[("m1", 100), ("m2", 10), ("m3", 1)]);
    assert_eq!(f.totals(&f.ctx()), (111, 3, 1));
}

/// 登录账号目录以前按自己的路径单独记账，与默认目录的副本重复；新扫描要撤掉旧行。
#[test]
fn rows_recorded_separately_before_are_replaced() {
    let f = Fixture::new();
    f.write(".claude", MAIN, &[("m1", 100)]);
    let copy = f.write("login", MAIN, &[("m1", 100), ("m2", 10)]);
    let own = f.write("login", "-repo/own.jsonl", &[("m3", 1)]);
    let provider = Provider {
        id: "p".into(),
        accounts: vec![ProviderAccount {
            id: "login".into(),
            kind: AccountKind::Login,
            cli_tool: Some("claude".into()),
            config_dir: Some(f.home.join("login").to_string_lossy().into_owned()),
            ..ProviderAccount::default()
        }],
        ..Provider::default()
    };
    let scanner = store("claude").unwrap().usage_scanner().unwrap();
    for path in [f.path(".claude", MAIN), copy, own] {
        f.service.scan_file(scanner, &path).unwrap();
    }
    let recorded = || -> u64 {
        let days = f.service.query_usage_activity(7, 7, None).unwrap().days;
        days.iter().map(|day| day.tokens).sum()
    };
    assert_eq!(recorded(), 211, "旧口径把副本算了两次");
    assert_eq!(f.totals(&f.ctx().with_providers(&[provider])), (111, 3, 2));
}

/// 一份副本缺席时（目录从设置里移除）另一份有新增，再加回来要重新并入它独有的消息；
/// 只是缺席则不动已记下的用量。
#[test]
fn a_copy_that_returns_unchanged_is_merged_again() {
    let f = Fixture::new();
    let without = RootContext::for_home(&f.home);
    f.write(".claude", MAIN, &[("m1", 100)]);
    f.write(A, MAIN, &[("m1", 100), ("only-a", 20)]);
    assert_eq!(f.total(), 120);
    assert_eq!(f.totals(&without).0, 120);
    f.write(".claude", MAIN, &[("m1", 100), ("only-default", 3)]);
    assert_eq!(f.totals(&without).0, 103);
    assert_eq!(f.total(), 123);

    // 反过来：默认目录那份缺席期间重算过，原样放回来。
    let default = f.path(".claude", MAIN);
    let parked = f.home.join("parked.jsonl");
    fs::rename(&default, &parked).unwrap();
    assert_eq!(f.total(), 123);
    f.write(A, MAIN, &[("m1", 100), ("only-a", 20), ("later-a", 4000)]);
    assert_eq!(f.total(), 4120);
    fs::rename(&parked, &default).unwrap();
    assert_eq!(f.total(), 4123);
}

/// 默认目录里以前扫过、没变过的文件不重读：升级后不会把历史全量重扫一遍。
#[test]
fn unchanged_files_are_not_read_again() {
    let f = Fixture::new();
    let default = f.write(".claude", MAIN, &[("m1", 100)]);
    let extra = f.write(A, "-repo/extra.jsonl", &[("m2", 10)]);
    let scanner = store("claude").unwrap().usage_scanner().unwrap();
    f.service.scan_file(scanner, &default).unwrap();
    let replace_keeping_identity = |path: &Path, id: &str, tokens: u64| {
        let metadata = fs::metadata(path).unwrap();
        let body = turn(id, tokens);
        assert_eq!(body.len() as u64, metadata.len());
        fs::write(path, body).unwrap();
        let file = fs::File::options().write(true).open(path).unwrap();
        file.set_modified(metadata.modified().unwrap()).unwrap();
    };
    replace_keeping_identity(&default, "m1", 999);
    assert_eq!(f.total(), 110);
    replace_keeping_identity(&extra, "m2", 99);
    assert_eq!(f.total(), 110);
}

/// 没有 id 的旧格式：文件内重复的行照旧各算一次，副本之间不重复。
#[test]
fn lines_without_ids_are_matched_across_copies() {
    let f = Fixture::new();
    let now = chrono::Utc::now().to_rfc3339();
    let line = |tokens: u64| {
        let usage = json!({"input_tokens":tokens,"output_tokens":0});
        format!(
            "{}\n",
            json!({"type":"assistant","timestamp":now,"message":{"usage":usage}})
        )
    };
    f.write_raw(A, MAIN, &format!("{}{}", line(5), line(5)));
    assert_eq!(f.total(), 10);
    f.write_raw(B, MAIN, &format!("{}{}{}", line(5), line(5), line(70)));
    assert_eq!(f.total(), 80);
}

#[test]
fn subagent_copies_follow_the_same_rule() {
    let f = Fixture::new();
    let body = |id: &str| turn(id, 10).replace("{\"", "{\"isSidechain\":true,\"");
    let side = "-repo/session/subagents/agent-1.jsonl";
    f.write(A, MAIN, &[("m1", 100)]);
    f.write_raw(A, side, &body("s1"));
    f.write(B, MAIN, &[("m1", 100)]);
    f.write_raw(B, side, &format!("{}{}", body("s1"), body("s2")));
    let (tokens, _, sessions) = f.totals(&f.ctx());
    assert_eq!((tokens, sessions), (120, 1));
}

/// `CLAUDE_CONFIG_DIR` 不计入用量；恰好指向已配置的目录时也不会多算。
#[test]
fn environment_directory_is_not_counted_on_its_own() {
    let f = Fixture::new();
    f.write(A, MAIN, &[("m1", 100)]);
    f.write("elsewhere", "-repo/x.jsonl", &[("m2", 7)]);
    let env = |dir: &str| f.ctx().with_env("CLAUDE_CONFIG_DIR", f.home.join(dir));
    assert_eq!(f.totals(&env("elsewhere")).0, 100);
    assert_eq!(f.totals(&env(A)).0, 100);
}

#[test]
fn wsl_homes_do_not_get_local_extra_directories() {
    let f = Fixture::new();
    f.write(A, MAIN, &[("m1", 100)]);
    let distro = WslDistro {
        name: "Ubuntu".to_string(),
        state: WslDistroState::Running,
        wsl_version: 2,
        is_default: true,
        default_user: Some("alice".to_string()),
        already_imported: false,
    };
    let wsl = collect_scan_roots(&f.ctx(), &[distro], true)
        .into_iter()
        .filter(|root| root.scanner.label() == "claude" && root.origin != ScanOrigin::Native)
        .count();
    assert_eq!(wsl, 1);
}

#[cfg(unix)]
#[test]
fn links_to_the_same_directory_are_counted_once() {
    let f = Fixture::new();
    f.write(".claude", MAIN, &[("m1", 100)]);
    fs::create_dir_all(f.home.join("accounts/b")).unwrap();
    std::os::unix::fs::symlink(f.home.join(".claude"), f.home.join(B)).unwrap();
    fs::create_dir_all(f.home.join(A)).unwrap();
    std::os::unix::fs::symlink(
        f.home.join(".claude/projects"),
        f.home.join(A).join("projects"),
    )
    .unwrap();
    assert_eq!(f.totals(&f.ctx()), (100, 1, 1));
    f.write(".claude", MAIN, &[("m1", 100), ("m2", 10)]);
    assert_eq!(f.totals(&f.ctx()), (110, 2, 1));
}

#[cfg(unix)]
#[test]
fn an_unreadable_copy_does_not_block_the_others() {
    use std::os::unix::fs::PermissionsExt;
    let f = Fixture::new();
    f.write(".claude", MAIN, &[("m1", 100)]);
    let locked = f.write(A, MAIN, &[("m1", 100), ("m2", 10)]);
    let mode = |mode| fs::set_permissions(&locked, fs::Permissions::from_mode(mode)).unwrap();
    mode(0o000);
    if fs::File::open(&locked).is_ok() {
        return; // root 不受权限限制
    }
    assert_eq!(f.total(), 100);
    mode(0o600);
    assert_eq!(f.total(), 110);
}

#[test]
fn paused_database_writes_stop_the_scan_and_resume_later() {
    let f = Fixture::new();
    f.write(A, MAIN, &[("m1", 100)]);
    f.service.set_background_write_gate(|| None);
    f.scan(&f.ctx());
    let days = f.service.query_usage_activity(7, 7, None).unwrap().days;
    assert_eq!(days.iter().map(|day| day.tokens).sum::<u64>(), 0);
    f.service
        .set_background_write_gate(|| Some(crate::services::BackgroundWritePermit::holding(())));
    assert_eq!(f.total(), 100);
}
