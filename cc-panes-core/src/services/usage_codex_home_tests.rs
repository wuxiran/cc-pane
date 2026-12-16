//! 每日用量同时统计 `~/.codex` 与 `CODEX_HOME`：不漏、不重复。环境值注入，不改进程环境。
use super::scan_roots::{collect_scan_roots, ScanOrigin};
use super::*;
use crate::models::WslDistroState;
use crate::repository::{Database, HistoryRepository};
use crate::services::cli_sessions::RootContext;
use serde_json::json;
use std::fs;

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

    fn ctx(&self) -> RootContext {
        RootContext::for_home(&self.home)
    }

    /// `CODEX_HOME` 指向主目录下的 `dir`。
    fn relocated(&self, dir: &str) -> RootContext {
        self.ctx().with_env("CODEX_HOME", self.home.join(dir))
    }

    /// 写一份累计用量依次为 `totals` 的会话。
    fn session(&self, codex_home: &str, name: &str, totals: &[u64]) -> PathBuf {
        let path = self
            .home
            .join(codex_home)
            .join("sessions/2026/12/16")
            .join(format!("rollout-{name}.jsonl"));
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let now = chrono::Utc::now().to_rfc3339();
        let mut body = format!(
            "{}\n",
            json!({"type":"session_meta","payload":{"id":name,"cwd":"/r"}})
        );
        let mut previous = 0;
        for total in totals {
            let usage = |tokens: u64| json!({"input_tokens":tokens,"cached_input_tokens":0,"output_tokens":0,"total_tokens":tokens});
            body += &format!(
                "{}\n",
                json!({"timestamp":now,"type":"event_msg","payload":{"type":"token_count",
                    "info":{"total_token_usage":usage(*total),"last_token_usage":usage(*total - previous)}}})
            );
            previous = *total;
        }
        fs::write(&path, body).unwrap();
        path
    }

    /// 扫两轮（第二轮不应改变任何数字），返回总 token。
    fn total(&self, ctx: &RootContext) -> u64 {
        let mut totals = [0, 0];
        for total in &mut totals {
            self.service.scan_roots(collect_scan_roots(ctx, &[], false));
            let days = self.service.query_usage_activity(7, 7, None).unwrap().days;
            *total = days.iter().map(|day| day.tokens).sum();
        }
        assert_eq!(totals[0], totals[1], "rescan must not change the total");
        totals[0]
    }
}

fn codex_roots(ctx: &RootContext) -> Vec<PathBuf> {
    collect_scan_roots(ctx, &[], false)
        .into_iter()
        .filter(|root| root.scanner.label() == "codex")
        .map(|root| root.path)
        .collect()
}

#[test]
fn both_directories_are_counted() {
    let f = Fixture::new();
    f.session(".codex", "old", &[100]);
    f.session("moved", "new", &[7]);
    assert_eq!(f.total(&f.ctx()), 100);
    assert_eq!(f.total(&f.relocated("moved")), 107);
}

#[test]
fn unset_blank_or_default_codex_home_adds_nothing() {
    let f = Fixture::new();
    let default = vec![f.home.join(".codex/sessions")];
    assert_eq!(codex_roots(&f.ctx()), default);
    assert_eq!(codex_roots(&f.ctx().with_env("CODEX_HOME", "")), default);
    assert_eq!(codex_roots(&f.ctx().with_env("CODEX_HOME", " ")), default);
    assert_eq!(codex_roots(&f.relocated(".codex")), default);
}

#[test]
fn wsl_homes_ignore_the_local_codex_home() {
    let f = Fixture::new();
    let distro = WslDistro {
        name: "Ubuntu".to_string(),
        state: WslDistroState::Running,
        wsl_version: 2,
        is_default: true,
        default_user: Some("alice".to_string()),
        already_imported: false,
    };
    let wsl: Vec<_> = collect_scan_roots(&f.relocated("moved"), &[distro], true)
        .into_iter()
        .filter(|root| root.scanner.label() == "codex" && root.origin != ScanOrigin::Native)
        .map(|root| root.path.to_string_lossy().replace('\\', "/"))
        .collect();
    assert_eq!(wsl, ["//wsl$/Ubuntu/home/alice/.codex/sessions"]);
}

#[cfg(unix)]
#[test]
fn links_to_a_known_directory_are_counted_once() {
    use crate::models::provider::{AccountKind, Provider, ProviderAccount};

    let f = Fixture::new();
    f.session(".codex", "a", &[100]);
    f.session("account", "b", &[10]);
    f.session(".cache/cc-panes/codex-home/s1", "c", &[1]);
    let provider = Provider {
        accounts: vec![ProviderAccount {
            id: "acct".to_string(),
            kind: AccountKind::Login,
            cli_tool: Some("codex".to_string()),
            config_dir: Some(f.home.join("account").to_string_lossy().into_owned()),
            ..ProviderAccount::default()
        }],
        ..Provider::default()
    };
    for target in [".codex", "account", ".cache/cc-panes/codex-home/s1"] {
        let link = f.home.join("link");
        std::os::unix::fs::symlink(f.home.join(target), &link).unwrap();
        let ctx = f
            .relocated("link")
            .with_providers(std::slice::from_ref(&provider));
        assert_eq!(codex_roots(&ctx).len(), 3, "{target}");
        assert_eq!(f.total(&ctx), 111, "{target}");
        fs::remove_file(link).unwrap();
    }
}

/// 整个目录复制过去后在任一边续写：算一次，取较长的那份；之后去掉 `CODEX_HOME` 也不翻倍。
#[test]
fn a_session_copied_to_codex_home_is_counted_once() {
    let f = Fixture::new();
    f.session(".codex", "a", &[100]);
    assert_eq!(f.total(&f.ctx()), 100);
    f.session("moved", "a", &[100]);
    assert_eq!(f.total(&f.relocated("moved")), 100);
    f.session("moved", "a", &[100, 150]);
    assert_eq!(f.total(&f.relocated("moved")), 150);
    assert_eq!(f.total(&f.ctx()), 100);
    f.session(".codex", "a", &[100, 150, 180]);
    assert_eq!(f.total(&f.relocated("moved")), 180);
}

/// 搬走（不是复制）：`~/.codex` 那份已经落库，文件没了行还在，不能再加一遍。
#[test]
fn a_session_moved_to_codex_home_replaces_its_old_rows() {
    let f = Fixture::new();
    let old = f.session(".codex", "a", &[100]);
    assert_eq!(f.total(&f.ctx()), 100);
    fs::remove_file(old).unwrap();
    f.session("moved", "a", &[100, 150]);
    assert_eq!(f.total(&f.relocated("moved")), 150);
}

/// 先在 `CODEX_HOME` 落库，后来又复制回 `~/.codex`：撤掉原来那份。
#[test]
fn a_session_copied_back_to_the_default_dir_is_counted_once() {
    let f = Fixture::new();
    f.session("moved", "a", &[100]);
    assert_eq!(f.total(&f.relocated("moved")), 100);
    let back = f.session(".codex", "a", &[100]);
    assert_eq!(f.total(&f.relocated("moved")), 100);
    fs::remove_file(back).unwrap();
    assert_eq!(f.total(&f.relocated("moved")), 100);
}
