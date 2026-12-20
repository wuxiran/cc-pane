use crate::models::{CliTool, LaunchProviderSelection};

use super::*;

fn request(project_path: &str) -> CreateSessionRequest {
    CreateSessionRequest {
        launch_cwd: None,
        launch_id: None,
        project_path: project_path.to_string(),
        cols: 120,
        rows: 30,
        workspace_name: Some("workspace".to_string()),
        provider_id: None,
        provider_account_id: None,
        model_id: None,
        provider_selection: LaunchProviderSelection::Inherit,
        launch_profile_id: None,
        workspace_path: None,
        workspace_snapshot_id: None,
        origin_layout_id: None,
        origin_tab_id: None,
        origin_terminal_pane_id: None,
        expected_saved_session_id: None,
        launch_claude: false,
        cli_tool: CliTool::Claude,
        resume_id: None,
        skip_mcp: false,
        append_system_prompt: None,
        initial_prompt: None,
        yolo_mode: None,
        adapter_options: None,
        extra_env: None,
        ssh: None,
        wsl: None,
        extra_mcp_servers: Vec::new(),
    }
}

#[test]
fn preserves_wsl_launch_on_non_wsl_host() {
    let mut req = request("D:/workspace/repo");
    req.workspace_path = Some("D:/workspace".to_string());
    req.wsl = Some(WslLaunchInfo {
        remote_path: "/mnt/d/workspace/repo".to_string(),
        workspace_remote_path: Some("/mnt/d/workspace".to_string()),
        distro: Some("Ubuntu".to_string()),
    });

    let normalized = normalize_session_request_for_host(req, false);

    assert!(normalized.wsl.is_some());
    assert_eq!(normalized.project_path, "D:/workspace/repo");
    assert_eq!(normalized.workspace_path.as_deref(), Some("D:/workspace"));
}

#[test]
fn converts_wsl_launch_to_local_paths_when_web_runs_inside_wsl() {
    let mut req = request("D:/workspace/repo");
    req.workspace_path = Some("D:/workspace".to_string());
    req.wsl = Some(WslLaunchInfo {
        remote_path: "/mnt/d/workspace/repo".to_string(),
        workspace_remote_path: Some("/mnt/d/workspace".to_string()),
        distro: Some("Ubuntu".to_string()),
    });

    let normalized = normalize_session_request_for_host(req, true);

    assert!(normalized.wsl.is_none());
    assert_eq!(normalized.project_path, "/mnt/d/workspace/repo");
    assert_eq!(
        normalized.workspace_path.as_deref(),
        Some("/mnt/d/workspace")
    );
}

#[test]
fn clears_windows_workspace_path_when_it_is_not_the_wsl_parent() {
    let mut req = request("D:/workspace/repo");
    req.workspace_path = Some("D:/workspace".to_string());
    req.wsl = Some(WslLaunchInfo {
        remote_path: "/home/dev/repo".to_string(),
        workspace_remote_path: None,
        distro: Some("Ubuntu".to_string()),
    });

    let normalized = normalize_session_request_for_host(req, true);

    assert_eq!(normalized.project_path, "/home/dev/repo");
    assert!(normalized.workspace_path.is_none());
    assert!(normalized.wsl.is_none());
}

#[test]
fn converts_local_windows_paths_when_web_runs_inside_wsl() {
    let mut req = request("D:\\workspace\\repo");
    req.workspace_path = Some("D:\\workspace".to_string());

    let normalized = normalize_session_request_for_host(req, true);

    assert_eq!(normalized.project_path, "/mnt/d/workspace/repo");
    assert_eq!(
        normalized.workspace_path.as_deref(),
        Some("/mnt/d/workspace")
    );
}

#[test]
fn converts_wsl_unc_paths_to_posix_paths() {
    assert_eq!(
        normalize_path_for_wsl(r#"\\wsl.localhost\Ubuntu\home\dev\repo"#).as_deref(),
        Some("/home/dev/repo")
    );
}

#[test]
fn leaves_an_existing_utf8_locale_alone() {
    for existing in ["en_US.UTF-8", "zh_CN.utf8", "C.UTF-8"] {
        let mut env = std::collections::HashMap::from([("LANG".to_string(), existing.to_string())]);

        ensure_utf8_locale_from(&mut env, |_| None);

        // 用户特意设的区域不能被覆盖：只有非 UTF-8 才补。
        assert_eq!(env.get("LANG").map(String::as_str), Some(existing));
        assert_eq!(env.get("LC_ALL"), None);
        assert_eq!(env.get("LC_CTYPE"), None);
    }
}

#[test]
fn fills_in_utf8_when_the_inherited_locale_is_not() {
    // LC_CTYPE=C 正是 macOS GUI 应用（Finder/Dock 启动）拉起会话时的实际形态。
    let mut env = std::collections::HashMap::from([("LANG".to_string(), "C".to_string())]);

    ensure_utf8_locale_from(&mut env, |_| None);

    assert_eq!(env.get("LANG").map(String::as_str), Some("C.UTF-8"));
    // LC_ALL 会碾平用户每一个 LC_* 细分设置，兜底绝不能用它。
    assert_eq!(env.get("LC_ALL"), None);
}

#[test]
fn never_overrides_user_lc_categories() {
    let mut env = std::collections::HashMap::from([
        ("LANG".to_string(), "C".to_string()),
        ("LC_TIME".to_string(), "zh_CN.UTF-8".to_string()),
        ("LC_COLLATE".to_string(), "zh_CN.UTF-8".to_string()),
    ]);

    ensure_utf8_locale_from(&mut env, |_| None);

    assert_eq!(env.get("LANG").map(String::as_str), Some("C.UTF-8"));
    assert_eq!(env.get("LC_TIME").map(String::as_str), Some("zh_CN.UTF-8"));
    assert_eq!(
        env.get("LC_COLLATE").map(String::as_str),
        Some("zh_CN.UTF-8")
    );
    assert_eq!(env.get("LC_ALL"), None);
}

#[test]
fn respects_an_explicit_lc_ctype() {
    // 字符集归 LC_CTYPE 管；用户显式设了就是有主张，不该被 LANG 兜底盖过去。
    let mut env = std::collections::HashMap::from([
        ("LC_CTYPE".to_string(), "en_US.UTF-8".to_string()),
        ("LANG".to_string(), "C".to_string()),
    ]);

    ensure_utf8_locale_from(&mut env, |_| None);

    assert_eq!(env.get("LANG").map(String::as_str), Some("C"));
}

#[test]
fn lc_all_wins_over_lang_when_deciding() {
    // 与 shell 的 ${LC_ALL:-${LANG:-}} 同序：LC_ALL 已是 UTF-8 就不该因 LANG 而改写。
    let mut env = std::collections::HashMap::from([
        ("LC_ALL".to_string(), "en_US.UTF-8".to_string()),
        ("LANG".to_string(), "C".to_string()),
    ]);

    ensure_utf8_locale_from(&mut env, |_| None);

    assert_eq!(env.get("LANG").map(String::as_str), Some("C"));
    assert_eq!(env.get("LC_ALL").map(String::as_str), Some("en_US.UTF-8"));
}

#[test]
fn falls_back_to_the_inherited_environment_only_when_the_map_is_silent() {
    // 请求自己没提 locale 时才看继承。map 空 + 继承也空 = macOS GUI 启动的实际
    // 形态（Finder/Dock 不传 LANG/LC_*），该补。
    let mut env = std::collections::HashMap::new();
    ensure_utf8_locale_from(&mut env, |_| None);
    assert_eq!(env.get("LANG").map(String::as_str), Some("C.UTF-8"));

    // 继承里已经是 UTF-8 → 不补。这条正是三平台结论分歧的来源：CI 的 macOS
    // runner 恰好带着这样的 LC_CTYPE，而它以前是从真实进程环境读的。
    let mut env = std::collections::HashMap::new();
    ensure_utf8_locale_from(&mut env, |key| {
        (key == "LC_CTYPE").then(|| "en_US.UTF-8".to_string())
    });
    assert_eq!(env.get("LANG"), None);
}

/// 前缀必须与前端 `paneTree.ts` 的 `generateId` 约定一致：前端会把这两个 id
/// 原样用作 tab / leaf 的 id，形态不同源会让日志和排查凭空多一层歧义。
#[test]
fn mints_anchors_with_frontend_id_prefixes() {
    let anchors = mint_birth_anchors();

    assert!(anchors.tab_id.starts_with("tab-"), "{}", anchors.tab_id);
    assert!(
        anchors.terminal_pane_id.starts_with("terminal-pane-"),
        "{}",
        anchors.terminal_pane_id
    );
}

/// 每次调用都必须是新的一组：复用会让两条会话的出生凭证撞在一起，
/// 恢复期就分不出谁是谁。
#[test]
fn mints_unique_anchors_per_call() {
    let first = mint_birth_anchors();
    let second = mint_birth_anchors();

    assert_ne!(first.tab_id, second.tab_id);
    assert_ne!(first.terminal_pane_id, second.terminal_pane_id);
    assert_ne!(first.tab_id, first.terminal_pane_id);
}

#[test]
fn ensure_cli_color_env_fills_term_and_force_color() {
    let mut env = std::collections::HashMap::new();
    crate::utils::ensure_cli_color_env(&mut env);
    assert_eq!(env.get("TERM").map(String::as_str), Some("xterm-256color"));
    assert_eq!(env.get("COLORTERM").map(String::as_str), Some("truecolor"));
    assert_eq!(env.get("FORCE_COLOR").map(String::as_str), Some("3"));
    assert_eq!(env.get("CLICOLOR_FORCE").map(String::as_str), Some("1"));
}

#[test]
fn ensure_cli_color_env_overrides_dumb_term_and_force_color_off() {
    let mut env = std::collections::HashMap::from([
        ("TERM".to_string(), "dumb".to_string()),
        ("FORCE_COLOR".to_string(), "0".to_string()),
        ("NO_COLOR".to_string(), "1".to_string()),
        ("NODE_DISABLE_COLORS".to_string(), "1".to_string()),
    ]);
    crate::utils::ensure_cli_color_env(&mut env);
    assert_eq!(env.get("TERM").map(String::as_str), Some("xterm-256color"));
    assert_eq!(env.get("FORCE_COLOR").map(String::as_str), Some("3"));
    assert!(!env.contains_key("NO_COLOR"));
    assert!(!env.contains_key("NODE_DISABLE_COLORS"));
}

#[test]
fn ensure_cli_color_env_keeps_explicit_force_color_level() {
    let mut env = std::collections::HashMap::from([("FORCE_COLOR".to_string(), "2".to_string())]);
    crate::utils::ensure_cli_color_env(&mut env);
    assert_eq!(env.get("FORCE_COLOR").map(String::as_str), Some("2"));
    assert_eq!(env.get("TERM").map(String::as_str), Some("xterm-256color"));
}
