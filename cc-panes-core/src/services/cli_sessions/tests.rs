//! 目录规则与能力登记。全部用临时目录和注入的环境值，不读进程环境和真实主目录。
use super::codex::parse_thread_names;
use super::*;
use crate::models::provider::{AccountKind, Provider, ProviderAccount};
use crate::services::account_dirs::claude_settings;
use std::fs;

fn roots(cli: &str, ctx: &RootContext, purpose: RootPurpose) -> Vec<PathBuf> {
    session_roots(store(cli).unwrap(), ctx, purpose)
        .into_iter()
        .map(|root| root.dir)
        .collect()
}

fn login_provider(cli: &str, dir: &Path) -> Provider {
    Provider {
        id: format!("p-{cli}"),
        accounts: vec![ProviderAccount {
            id: format!("{cli}-acct"),
            name: format!("{cli} name"),
            kind: AccountKind::Login,
            cli_tool: Some(cli.to_string()),
            config_dir: Some(dir.to_string_lossy().into_owned()),
            ..ProviderAccount::default()
        }],
        ..Provider::default()
    }
}

fn mkdir(path: PathBuf) -> PathBuf {
    fs::create_dir_all(&path).unwrap();
    path
}

#[test]
fn claude_roots_by_purpose() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path();
    let default = home.join(".claude/projects");
    let extra_b = mkdir(home.join("accounts/222/config/projects"));
    let extra_a = mkdir(home.join("accounts/111/config/projects"));
    let account = mkdir(home.join("login/projects"));
    let ctx = RootContext::for_home(home)
        .with_env("CLAUDE_CONFIG_DIR", "/env-config")
        .with_provider_config_dir(Some("/provider-config".into()))
        .with_extra_account_dirs(claude_settings(&["~/accounts/*/config"], None))
        .with_providers(&[login_provider("claude", &home.join("login"))]);
    let env = PathBuf::from("/env-config/projects");
    let everywhere = vec![
        PathBuf::from("/provider-config/projects"),
        env.clone(),
        default.clone(),
        extra_a.clone(),
        extra_b.clone(),
        account.clone(),
    ];

    assert_eq!(roots("claude", &ctx, RootPurpose::Lookup), everywhere);
    assert_eq!(roots("claude", &ctx, RootPurpose::Index), everywhere);
    assert_eq!(
        roots("claude", &ctx, RootPurpose::List),
        vec![env, account.clone()]
    );
    // 用量口径不随环境变量变，否则历史总数会跳。
    assert_eq!(
        roots("claude", &ctx, RootPurpose::Usage),
        vec![default, extra_a, extra_b, account]
    );
}

#[test]
fn blank_environment_values_count_as_unset() {
    let home = Path::new("/nowhere/home");
    let ctx = RootContext::for_home(home)
        .with_env("CLAUDE_CONFIG_DIR", "")
        .with_env("CODEX_HOME", " ");
    for purpose in [RootPurpose::Lookup, RootPurpose::Index, RootPurpose::List] {
        assert_eq!(
            roots("claude", &ctx, purpose),
            vec![home.join(".claude/projects")]
        );
        assert_eq!(
            roots("codex", &ctx, purpose),
            vec![home.join(".codex/sessions")]
        );
    }
}

#[test]
fn codex_roots_by_purpose() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path();
    let legacy_home = home.join(".cache/cc-panes/codex-home");
    let legacy = mkdir(legacy_home.join("session-1/sessions"));
    mkdir(legacy_home.join("session-without-sessions"));
    let account = mkdir(home.join("login/sessions"));
    let ctx = RootContext::for_home(home)
        .with_env("CODEX_HOME", "/codex-home")
        .with_providers(&[login_provider("codex", &home.join("login"))]);
    let env = PathBuf::from("/codex-home/sessions");

    assert_eq!(
        roots("codex", &ctx, RootPurpose::Lookup),
        vec![env.clone(), account.clone(), legacy.clone()]
    );
    let current = vec![env, account.clone()];
    assert_eq!(roots("codex", &ctx, RootPurpose::Index), current);
    assert_eq!(roots("codex", &ctx, RootPurpose::List), current);
    assert_eq!(
        roots("codex", &ctx, RootPurpose::Usage),
        vec![home.join(".codex/sessions"), account]
    );
    assert_eq!(store("codex").unwrap().legacy_usage_roots(home), [legacy]);
}

#[test]
fn account_roots_keep_their_owner_unless_they_are_the_default_dir() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path();
    mkdir(home.join(".claude/projects"));
    mkdir(home.join("other/projects"));
    let ctx = RootContext::for_home(home).with_providers(&[
        login_provider("claude", &home.join(".claude")),
        login_provider("claude", &home.join("other")),
        // 别的 CLI 的账号、目录不存在的账号都不算。
        login_provider("codex", &home.join("other")),
        login_provider("claude", &home.join("missing")),
    ]);
    let listed = session_roots(store("claude").unwrap(), &ctx, RootPurpose::List);
    assert_eq!(listed.len(), 2);
    assert_eq!(listed[0].account_id, None);
    assert_eq!(listed[1].dir, home.join("other/projects"));
    assert_eq!(listed[1].account_name.as_deref(), Some("claude name"));
}

#[cfg(unix)]
#[test]
fn symlinked_directories_are_one_root_except_for_usage() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path();
    mkdir(home.join(".claude/projects"));
    std::os::unix::fs::symlink(home.join(".claude"), home.join("alias")).unwrap();
    let ctx = RootContext::for_home(home)
        .with_providers(&[login_provider("claude", &home.join("alias"))]);
    for purpose in [RootPurpose::Lookup, RootPurpose::Index, RootPurpose::List] {
        assert_eq!(
            roots("claude", &ctx, purpose),
            vec![home.join(".claude/projects")]
        );
    }
    assert_eq!(roots("claude", &ctx, RootPurpose::Usage).len(), 2);
}

#[test]
fn opencode_database_follows_the_variables_each_reader_knows() {
    let home = Path::new("/nowhere/home");
    let default = home.join(".local/share/opencode/opencode.db");
    let one = |ctx: &RootContext, purpose| {
        let found = roots("opencode", ctx, purpose);
        assert_eq!(found.len(), 1);
        found[0].clone()
    };
    let ctx = RootContext::for_home(home);
    assert_eq!(one(&ctx, RootPurpose::Usage), default);
    assert_eq!(one(&ctx, RootPurpose::List), default);

    let list = ctx.clone().with_env("OPENCODE_DATA_DIR", "/data");
    assert_eq!(
        one(&list, RootPurpose::List),
        Path::new("/data/opencode.db")
    );
    assert_eq!(one(&list, RootPurpose::Usage), default);

    let xdg = ctx.clone().with_env("XDG_DATA_HOME", "/xdg");
    assert_eq!(
        one(&xdg, RootPurpose::Usage),
        Path::new("/xdg/opencode/opencode.db")
    );
    let named = xdg.with_env("OPENCODE_DB", "mine.db");
    assert_eq!(
        one(&named, RootPurpose::Usage),
        Path::new("/xdg/opencode/mine.db")
    );
    // 相对路径没有 XDG_DATA_HOME 可挂：用默认库。
    let relative = ctx.with_env("OPENCODE_DB", "mine.db");
    assert_eq!(one(&relative, RootPurpose::Usage), default);
}

#[test]
fn usage_labels_and_capabilities_stay_as_persisted() {
    let labels: Vec<_> = stores()
        .filter_map(|store| Some(store.usage_scanner()?.label()))
        .collect();
    assert_eq!(
        labels,
        [
            "claude",
            "codex",
            "pi",
            "omp",
            "gemini",
            "opencode",
            "grokbuild"
        ]
    );
    let with = |has: fn(&dyn CliSessionStore) -> bool| -> Vec<_> {
        stores()
            .filter(|store| has(*store))
            .map(|store| store.id())
            .collect()
    };
    assert_eq!(
        with(|store| store.context_reader().is_some()),
        ["claude", "codex", "pi", "omp"]
    );
    assert_eq!(
        with(|store| store.cost_reader().is_some()),
        ["claude", "codex"]
    );
    assert_eq!(
        with(|store| store.lister().is_some()),
        ["claude", "codex", "opencode", "cursor", "freehand"]
    );
    assert!(store("kimi").is_none());
    assert!(store("none").is_none());
}

#[test]
fn claude_last_prompt_is_found_in_any_known_root() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path();
    let project = mkdir(home.join("accounts/1/config/projects/-work-app"));
    let line = serde_json::json!({"type": "user", "message": {"content": "hello there"}});
    fs::write(project.join("sid.jsonl"), format!("{line}\n")).unwrap();
    let roots = session_roots(
        store("claude").unwrap(),
        &RootContext::for_home(home)
            .with_extra_account_dirs(claude_settings(&["~/accounts/*/config"], None)),
        RootPurpose::Lookup,
    );
    let prompt = |project_path: &str| {
        claude::last_prompt_in(
            &roots,
            &LastPromptQuery {
                project_path,
                session_id: "sid",
                runtime_kind: None,
                wsl_distro: None,
            },
        )
        .unwrap()
    };
    assert_eq!(prompt("/work/app").as_deref(), Some("hello there"));
    assert_eq!(prompt("/work/other"), None);
}

#[test]
fn codex_thread_names_last_write_wins() {
    let names = parse_thread_names(
        "{\"id\":\"a\",\"thread_name\":\"old\"}\n{\"id\":\"a\",\"thread_name\":\"起草委托书\"}\n{\"id\":\"b\",\"thread_name\":\"\"}\nnot json\n",
    );
    assert_eq!(names.get("a").map(String::as_str), Some("起草委托书"));
    assert!(!names.contains_key("b"));
}

/// 自定义启动程序换掉的配置目录只有 hook 知道；切换账号会留下几份，读最近写过的那份。
#[test]
fn transcripts_are_found_in_learned_roots_and_the_newest_copy_wins() {
    let home = tempfile::tempdir().unwrap();
    let id = "11111111-2222-3333-4444-555555555555";
    let write = |root: &str, age_secs: u64| {
        let dir = home.path().join(root).join("-work-app");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(format!("{id}.jsonl"));
        std::fs::write(&path, "{}\n").unwrap();
        let time = std::time::SystemTime::now() - std::time::Duration::from_secs(age_secs);
        let file = std::fs::File::options().write(true).open(&path).unwrap();
        file.set_modified(time).unwrap();
        path
    };
    let learned = |cli: &str, root: &str| {
        let dir = home.path().join(root).to_string_lossy().into_owned();
        (cli.to_string(), dir)
    };
    let locate = |roots: Vec<(String, String)>| {
        let ctx = RootContext::for_home(home.path()).with_learned_roots(roots);
        let reader = store("claude").unwrap().transcript_reader().unwrap();
        reader.locate(&ctx, id, None)
    };
    let a = write("accounts/a/projects", 60);
    assert_eq!(locate(vec![]), None);
    assert_eq!(locate(vec![learned("codex", "accounts/a/projects")]), None);
    let roots = vec![learned("claude", "accounts/a/projects")];
    assert_eq!(locate(roots.clone()), Some(a.clone()));
    let default = write(".claude/projects", 600);
    assert_eq!(locate(roots.clone()), Some(a));
    write(".claude/projects", 0);
    assert_eq!(locate(roots), Some(default));
}
