use super::*;

#[test]
fn a_panic_in_one_tab_does_not_poison_every_other_dsh_tab() {
    let temp = tempfile::tempdir().unwrap();
    let paths = AppPaths::new(Some(temp.path().to_string_lossy().into_owned()));
    let service = Arc::new(DshService::new(&paths));
    let poisoner = service.clone();
    let _ = std::thread::spawn(move || {
        let _guard = poisoner.running.lock().unwrap();
        panic!("simulated panic while holding the dsh registry");
    })
    .join();
    assert!(service.running.is_poisoned());
    assert_eq!(service.stop("other-tab"), Ok(false));
}

#[test]
fn parses_the_startup_line_dsh_actually_prints() {
    assert_eq!(
        parse_startup_port("dsh web: http://127.0.0.1:31801"),
        Some(31801)
    );
}

#[test]
fn keeps_the_launch_token_that_0_2_prints() {
    // 实测 0.2.2-rc.5 的启动行；裸地址会被 401 拒掉。
    let line = "dsh web: http://127.0.0.1:53943/?token=x2Q7Ba0wV-ohrTBsjbBUM";
    assert_eq!(
        parse_startup_line(line),
        Some((
            53943,
            "http://127.0.0.1:53943/?token=x2Q7Ba0wV-ohrTBsjbBUM".to_string()
        ))
    );
    // 第二行「opening the default browser」不带地址，不能被误认。
    assert_eq!(
        parse_startup_line("dsh web: opening the default browser; pass --no-open to disable"),
        None
    );
}

#[test]
fn ignores_lines_without_a_url() {
    assert_eq!(parse_startup_port("booting profile web"), None);
    assert_eq!(parse_startup_port(""), None);
}

#[test]
fn tolerates_trailing_path_and_whitespace() {
    assert_eq!(
        parse_startup_port("  dsh web: http://127.0.0.1:8080/  "),
        Some(8080)
    );
}

#[test]
fn empty_spec_produces_no_patch_file() {
    let spec = DshLaunchSpec::default();
    assert_eq!(DshService::build_patch(&spec), "[]");
}

#[test]
fn patch_uses_insert_so_rows_are_added_not_matched() {
    // 带 id 的顶层 patch 是「改已有行」，对不存在的 id 只会 warn 后跳过；
    // 插入必须走 insert。这条断言就是拦「顺手改成 id 形态」的。
    let spec = DshLaunchSpec {
        mcp_url: Some("http://127.0.0.1:5173/mcp?token=x".into()),
        ..Default::default()
    };
    let patch: serde_json::Value = serde_json::from_str(&DshService::build_patch(&spec)).unwrap();
    let rows = patch.as_array().unwrap();
    assert_eq!(rows.len(), 1);
    assert!(rows[0].get("id").is_none());
    let inserted = rows[0]["insert"].as_array().unwrap();
    assert_eq!(inserted[0]["id"], CCPANES_MCP_ROW_ID);
    assert_eq!(inserted[0]["name"], "@deepseek-ai/dsh-mcp-client");
    assert_eq!(inserted[0]["config"]["transport"], "streamable-http");
}

#[test]
fn skill_rows_opt_out_of_default_roots() {
    // includeDefaultRoots 必须是 false：默认根会扫用户项目里的
    // .dsh/.agents，那不归我们管，混进来会让「CC-Panes 注入了哪些 skill」
    // 变得不可解释。
    let spec = DshLaunchSpec {
        skill_dirs: vec!["D:/managed/skills".into()],
        ..Default::default()
    };
    let patch: serde_json::Value = serde_json::from_str(&DshService::build_patch(&spec)).unwrap();
    let row = &patch[0]["insert"][0];
    assert_eq!(row["id"], CCPANES_SKILLS_ROW_ID);
    assert_eq!(row["config"]["includeDefaultRoots"], false);
    assert_eq!(row["config"]["customSkillDirs"][0], "D:/managed/skills");
}

#[test]
fn hooks_row_omits_project_dir_when_absent() {
    let spec = DshLaunchSpec {
        hooks_config_path: Some("D:/managed/hooks.json".into()),
        ..Default::default()
    };
    let patch: serde_json::Value = serde_json::from_str(&DshService::build_patch(&spec)).unwrap();
    let config = &patch[0]["insert"][0]["config"];
    assert_eq!(config["configPath"], "D:/managed/hooks.json");
    assert!(config.get("projectDir").is_none());
}

#[test]
fn launch_materials_live_outside_every_dsh_home() {
    // hooks.json 与 patch 是 CC-Panes 的注入：落在 overlay 目录，托管 home 里
    // 一个都没有——同步因此不可能把它们带进用户的 ~/.dsh。
    let temp = tempfile::tempdir().unwrap();
    let paths = AppPaths::new(Some(temp.path().to_string_lossy().into_owned()));
    let service = DshService::new(&paths);
    let mut spec = DshLaunchSpec {
        workspace_path: Some("D:/ws/demo".into()),
        mcp_url: Some("http://127.0.0.1:1/mcp".into()),
        ..Default::default()
    };
    service
        .apply_hooks(&mut spec, Path::new("D:/bin/hook.exe"))
        .unwrap();
    let hooks = PathBuf::from(spec.hooks_config_path.as_deref().unwrap());
    assert!(hooks.starts_with(&service.overlay_dir), "{hooks:?}");
    assert!(!hooks.starts_with(service.managed_home()));
    let patch = DshService::write_launch_materials(&service.overlay_dir, "web.patch.json", &spec)
        .unwrap()
        .unwrap();
    assert!(patch.starts_with(&service.overlay_dir));
    assert!(!service.managed_home().exists());
}

#[test]
fn user_env_files_and_provider_routes_win_over_ours() {
    let temp = tempfile::tempdir().unwrap();
    let paths = AppPaths::new(Some(temp.path().to_string_lossy().into_owned()));
    let service = DshService::new(&paths);
    let home = service.managed_home().to_path_buf();
    std::fs::create_dir_all(home.join("profiles/web")).unwrap();
    std::fs::write(
        home.join(".env"),
        "# mine\nexport DEEPSEEK_API_KEY=sk-user\n",
    )
    .unwrap();
    std::fs::write(
        home.join("profiles/web/cordis.patch.yml"),
        "- id: llm-pi-ai\n  config:\n    providers:\n      acme:\n        api: user-owned\n      mine:\n        api: x\n",
    )
    .unwrap();
    let mut spec = DshLaunchSpec {
        env: vec![
            ("DEEPSEEK_API_KEY".into(), "sk-ccpanes".into()),
            ("CCPANES_ACME_API_KEY".into(), "sk-acme".into()),
        ],
        providers: Some(serde_json::json!({
            "acme": { "api": "ccpanes" },
            "ccpanes-only": { "api": "y" },
        })),
        ..Default::default()
    };
    service.yield_to_user_config(&mut spec, &service.user_patch_layers("web"));
    let names: Vec<_> = spec.env.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(
        names,
        ["CCPANES_ACME_API_KEY"],
        "用户 .env 里的 key 不被我们盖掉"
    );
    let providers = spec.providers.unwrap();
    assert_eq!(providers["acme"]["api"], "user-owned");
    assert_eq!(providers["mine"]["api"], "x");
    assert_eq!(providers["ccpanes-only"]["api"], "y");
}

#[test]
fn same_workspace_maps_to_one_key_regardless_of_spelling() {
    // 同一路径必须恒等映射，否则同一工作空间会开出两个实例——
    // API key 与会话历史又退化成「每个标签各一份」。
    let a = workspace_key(Some(r"D:\04_workspace_rust\cc-book"));
    let b = workspace_key(Some("d:/04_workspace_rust/cc-book/"));
    assert_eq!(a, b, "分隔符/大小写/尾斜杠差异不该分裂实例");
    assert!(a.starts_with("cc-book-"), "键应带可读前缀便于排障: {a}");
}

#[test]
fn different_workspaces_do_not_collide() {
    let a = workspace_key(Some("D:/ws/alpha"));
    let b = workspace_key(Some("D:/ws/beta"));
    assert_ne!(a, b);
}

#[test]
fn tabs_without_a_workspace_share_one_default_instance() {
    // 不是「各开各的」：否则未归属工作空间的标签又退化成每标签一个实例。
    assert_eq!(workspace_key(None), "default");
    assert_eq!(workspace_key(Some("   ")), "default");
}

#[test]
fn launch_materials_never_touch_the_settings_file() {
    // settings.yaml 是 **dsh 自己的**可读写状态文件（它往里存
    // ui-onboarding 等用户设置）。我们曾整份覆盖它——用户在 dsh UI 里
    // 改的东西会在下次开标签时被抹掉。Provider 因此改走 patch 的
    // llm-pi-ai 行。这条测试就是那个边界的守卫。
    let dir = std::env::temp_dir().join(format!(
        "ccpanes-dsh-test-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let settings = dir.join("settings.yaml");
    std::fs::write(
        &settings,
        "ui-onboarding:
  welcomeNoticeVersion: keep-me
",
    )
    .unwrap();

    let spec = DshLaunchSpec {
        providers: Some(serde_json::json!({ "acme": { "api": "openai-completions" } })),
        ..Default::default()
    };
    DshService::write_launch_materials(&dir, "ccpanes.patch.yml", &spec).unwrap();

    assert_eq!(
        std::fs::read_to_string(&settings).unwrap(),
        "ui-onboarding:
  welcomeNoticeVersion: keep-me
",
        "settings.yaml 归 dsh 所有，我们不得写入"
    );
    let patch = std::fs::read_to_string(dir.join("ccpanes.patch.yml")).unwrap();
    assert!(
        patch.contains("llm-pi-ai"),
        "provider 应落在 patch 里: {patch}"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn provider_patch_targets_the_existing_row_instead_of_inserting() {
    // llm-pi-ai 是合成树里**已存在**的行：insert 一个同 id 的新行会变成
    // 两条同名路由。必须走「带 id 的顶层 patch」改它。
    let spec = DshLaunchSpec {
        providers: Some(serde_json::json!({ "acme": { "api": "openai-completions" } })),
        ..Default::default()
    };
    let patch: serde_json::Value = serde_json::from_str(&DshService::build_patch(&spec)).unwrap();
    let rows = patch.as_array().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["id"], "llm-pi-ai");
    assert!(rows[0].get("insert").is_none(), "provider 不该走 insert");
    assert_eq!(
        rows[0]["config"]["providers"]["acme"]["api"],
        "openai-completions"
    );
}

#[test]
fn dropping_hooks_leaves_the_other_injections_intact() {
    // 降级路径的形状：hooks 桥装不上时，start() 把 hooks_config_path 摘掉
    // 再生成 patch。MCP 与 skills 必须原样保留——它们零额外依赖，
    // 不该被 hooks 的失败连累。
    let mut spec = DshLaunchSpec {
        mcp_url: Some("http://127.0.0.1:1/mcp".into()),
        skill_dirs: vec!["D:/s".into()],
        hooks_config_path: Some("D:/h.json".into()),
        ..Default::default()
    };
    spec.hooks_config_path = None;
    let patch: serde_json::Value = serde_json::from_str(&DshService::build_patch(&spec)).unwrap();
    let inserted = patch[0]["insert"].as_array().unwrap();
    assert_eq!(inserted.len(), 2);
    assert_eq!(inserted[0]["id"], CCPANES_MCP_ROW_ID);
    assert_eq!(inserted[1]["id"], CCPANES_SKILLS_ROW_ID);
}

#[test]
fn hook_packages_resolve_under_the_profile_node_modules() {
    let dir = hook_package_dir(Path::new("D:/home"), "@deepseek-ai/dsh-hooks-claude-code");
    // scope 与包名必须是两级目录，拼成一级找不到（探测恒为 false →
    // 每次启动都重装一遍）。
    assert!(
        dir.ends_with("@deepseek-ai/dsh-hooks-claude-code"),
        "{dir:?}"
    );
    assert!(dir
        .to_string_lossy()
        .replace('\\', "/")
        .contains("profiles/web/node_modules/"));
}

#[test]
fn hook_packages_are_pinned_to_the_dsh_version() {
    // npm `latest` 停在 0.0.1-rc.x，被 dsh 0.2.x 的兼容检查拒装（实测）。
    assert_eq!(
        hook_package_spec("@deepseek-ai/dsh-hooks-claude-code", Some("0.2.2-rc.5")),
        "@deepseek-ai/dsh-hooks-claude-code@0.2.2-rc.5"
    );
    assert_eq!(
        hook_package_spec("@deepseek-ai/dsh-hook-protocol", None),
        "@deepseek-ai/dsh-hook-protocol"
    );
}

#[test]
fn stale_hook_package_counts_as_missing() {
    let home = tempfile::tempdir().unwrap();
    let package = "@deepseek-ai/dsh-hook-protocol";
    assert!(!hook_package_current(home.path(), package, None));
    let dir = hook_package_dir(home.path(), package);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("package.json"), r#"{"version":"0.0.1-rc.1"}"#).unwrap();
    assert!(hook_package_current(home.path(), package, None));
    assert!(!hook_package_current(
        home.path(),
        package,
        Some("0.2.2-rc.5")
    ));
    assert!(hook_package_current(
        home.path(),
        package,
        Some("0.0.1-rc.1")
    ));
}

#[test]
fn all_three_injections_share_one_insert_row() {
    let spec = DshLaunchSpec {
        mcp_url: Some("http://127.0.0.1:1/mcp".into()),
        skill_dirs: vec!["D:/s".into()],
        hooks_config_path: Some("D:/h.json".into()),
        project_dir: Some("D:/proj".into()),
        ..Default::default()
    };
    let patch: serde_json::Value = serde_json::from_str(&DshService::build_patch(&spec)).unwrap();
    assert_eq!(patch.as_array().unwrap().len(), 1);
    assert_eq!(patch[0]["insert"].as_array().unwrap().len(), 3);
    assert_eq!(patch[0]["insert"][2]["config"]["projectDir"], "D:/proj");
}

fn spec_with_dirs(project_dir: Option<&str>, workspace_path: Option<&str>) -> DshLaunchSpec {
    DshLaunchSpec {
        mcp_url: None,
        skill_dirs: Vec::new(),
        hooks_config_path: None,
        project_dir: project_dir.map(str::to_string),
        workspace_path: workspace_path.map(str::to_string),
        env: Vec::new(),
        providers: None,
        executable_override: None,
    }
}

#[test]
fn launch_cwd_prefers_project_dir_then_workspace() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let workspace = tempfile::tempdir().unwrap();

    let spec = spec_with_dirs(
        Some(project.path().to_str().unwrap()),
        Some(workspace.path().to_str().unwrap()),
    );
    assert_eq!(resolve_launch_cwd(&spec, home.path()), project.path());

    // project_dir 不可用时降到 workspace_path，而不是继承宿主 cwd。
    let spec = spec_with_dirs(
        Some("D:/definitely/not/here"),
        Some(workspace.path().to_str().unwrap()),
    );
    assert_eq!(resolve_launch_cwd(&spec, home.path()), workspace.path());
}

/// 回归守卫：两个目录都不可用时必须落到 `$DSH_HOME`，**绝不能继承宿主 cwd**。
///
/// 旧实现在这里什么都不做，于是 dsh 继承了宿主的 cwd；`tauri dev` 从
/// `src-tauri/` 起进程，dsh 便把 `src-tauri` 当工作空间根，在 tauri watcher
/// 盯着的目录上激起全树 FS 事件，dev 被反复杀掉重建。
#[test]
fn launch_cwd_never_inherits_host_cwd() {
    let home = tempfile::tempdir().unwrap();

    for spec in [
        spec_with_dirs(None, None),
        spec_with_dirs(Some("D:/definitely/not/here"), None),
        spec_with_dirs(Some("D:/nope"), Some("D:/also/nope")),
    ] {
        let cwd = resolve_launch_cwd(&spec, home.path());
        assert_eq!(
            cwd,
            home.path(),
            "无可用目录时必须落到 $DSH_HOME，而不是继承宿主 cwd"
        );
        assert_ne!(
            cwd,
            std::env::current_dir().unwrap(),
            "绝不能解析成宿主进程的 cwd"
        );
    }
}

/// 本机联调：真实 dsh + 假的用户 home（`DSH_HOME` 指过去，探测即命中它）。
///
/// ```text
/// DSH_HOME=<假用户 home> DSH_LIVE_DATA=<空数据目录> DSH_LIVE_ACP_OUT=<json> \
///   [DSH_LIVE_HOOK_BIN=<hook 二进制>] [DSH_LIVE_STEP=start|stop|sync] \
///   cargo test -p cc-panes-core live_shared_home -- --ignored --nocapture
/// ```
///
/// 关联 → 起 web（两个标签 + 模拟重启后的第二个服务）→ 准备 ACP → 停。
/// 每步打印，供 docs/91 §12 的实测记录用。
#[test]
#[ignore = "needs a real dsh install"]
fn live_shared_home() {
    let data = std::env::var("DSH_LIVE_DATA").expect("DSH_LIVE_DATA");
    let paths = AppPaths::new(Some(data.clone()));
    let service = Arc::new(DshService::new(&paths));
    let project = PathBuf::from(&data).join("project");
    std::fs::create_dir_all(&project).unwrap();
    let (user, decision) = service.link_status();
    println!("detected user home: {user:?} decision: {decision:?}");
    let step = std::env::var("DSH_LIVE_STEP").unwrap_or_else(|_| "all".into());
    if step == "sync" {
        println!("{:#?}", service.sync_now());
        return;
    }
    if step == "stop" {
        // 接管上一步留下的实例并停掉它（停止后会同步一轮，在后台线程；这里再同步一次等它落定）。
        let adopted = service
            .start("tab-stop", &DshLaunchSpec::default())
            .expect("adopt");
        println!("adopted pid {}", adopted.pid);
        assert_eq!(service.stop("tab-stop"), Ok(true));
        println!("final sync: {:#?}", service.sync_now());
        return;
    }
    let summary = service.link_user_home().expect("link");
    println!("link summary: {summary:#?}");

    let mut spec = DshLaunchSpec {
        mcp_url: Some("http://127.0.0.1:9/mcp?token=probe".into()),
        project_dir: Some(project.to_string_lossy().into_owned()),
        workspace_path: Some(project.to_string_lossy().into_owned()),
        ..Default::default()
    };
    if let Ok(hook) = std::env::var("DSH_LIVE_HOOK_BIN") {
        service.apply_hooks(&mut spec, Path::new(&hook)).unwrap();
    }
    let first = service.start("tab-a", &spec).expect("dsh web start");
    let second = service.start("tab-b", &spec).expect("second tab");
    assert_eq!(first.pid, second.pid, "second tab must reuse the process");
    // 模拟 CC-Panes 重启：新的服务实例必须接管而不是再起一个写者。
    let restarted = Arc::new(DshService::new(&paths));
    let adopted = restarted.start("tab-c", &spec).expect("adopt");
    assert_eq!(
        adopted.pid, first.pid,
        "a restarted CC-Panes must adopt, not spawn"
    );
    println!("web instance: {first:#?}");
    println!(
        "hooks bridge installed in managed web profile: {}",
        HOOK_BRIDGE_PACKAGES
            .iter()
            .all(|pkg| hook_package_dir(service.managed_home(), pkg).is_dir())
    );

    let acp = service.prepare_acp(&spec).expect("prepare acp");
    if let Ok(out) = std::env::var("DSH_LIVE_ACP_OUT") {
        let json = serde_json::json!({
            "profile": acp.profile,
            "program": acp.program,
            "args": acp.args,
            "env": acp.env.iter().cloned().collect::<HashMap<_, _>>(),
            "dshHome": acp.dsh_home,
            "webPid": first.pid,
            "webUrl": first.url,
        });
        std::fs::write(out, serde_json::to_string_pretty(&json).unwrap()).unwrap();
    }
    if step == "start" {
        println!("leaving the web instance running (pid {})", first.pid);
        return;
    }
    drop(restarted);
    // 释放两个引用：第一个不该真停。
    assert_eq!(service.stop("tab-a"), Ok(false));
    assert_eq!(service.stop("tab-b"), Ok(true));
    println!("final sync: {:#?}", service.sync_now());
}
