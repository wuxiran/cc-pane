use super::{
    collect_scan_roots, match_registered_project, normalize_path, RegisteredProject, ScanRoot,
};
use crate::models::{WslDistro, WslDistroState};
use crate::services::cli_sessions::RootContext;

fn test_ctx() -> RootContext {
    RootContext::for_home(std::path::Path::new("/nowhere/home"))
}

fn running_distro() -> WslDistro {
    WslDistro {
        name: "Ubuntu".to_string(),
        state: WslDistroState::Running,
        wsl_version: 2,
        is_default: true,
        default_user: Some("tester".to_string()),
        already_imported: false,
    }
}

#[test]
fn startup_gate_excludes_wsl_roots_even_when_cache_says_running() {
    let roots = collect_scan_roots(&test_ctx(), Vec::new(), &[running_distro()], false);
    assert!(roots.iter().all(|root| root.source == "local"));
}

#[test]
fn periodic_scan_includes_running_wsl_cli_roots_only_when_allowed() {
    let roots = collect_scan_roots(&test_ctx(), Vec::new(), &[running_distro()], true);
    let codex = roots
        .iter()
        .find(|root| root.source == "wsl" && root.cli_tool == "codex")
        .expect("WSL Codex root");
    let claude = roots
        .iter()
        .find(|root| root.source == "wsl" && root.cli_tool == "claude")
        .expect("WSL Claude root");
    assert!(claude
        .path
        .to_string_lossy()
        .replace('\\', "/")
        .ends_with("wsl$/Ubuntu/home/tester/.claude/projects"));
    let pi = roots
        .iter()
        .find(|root| root.source == "wsl" && root.cli_tool == "pi")
        .expect("WSL Pi root");
    let omp = roots
        .iter()
        .find(|root| root.source == "wsl" && root.cli_tool == "omp")
        .expect("WSL Oh My Pi root");
    assert_eq!(codex.wsl_distro.as_deref(), Some("Ubuntu"));
    assert_eq!(pi.wsl_distro.as_deref(), Some("Ubuntu"));
    assert_eq!(omp.wsl_distro.as_deref(), Some("Ubuntu"));
    assert!(omp
        .path
        .to_string_lossy()
        .replace('\\', "/")
        .ends_with(".omp/agent/sessions"));
}

#[test]
fn local_scan_includes_pi_agent_sessions() {
    let roots = collect_scan_roots(&test_ctx(), Vec::new(), &[], false);
    let pi = roots
        .iter()
        .find(|root| root.source == "local" && root.cli_tool == "pi")
        .expect("local Pi root");
    assert!(pi.path.ends_with(".pi/agent/sessions"));
    let omp = roots
        .iter()
        .find(|root| root.source == "local" && root.cli_tool == "omp")
        .expect("local Oh My Pi root");
    assert!(omp.path.ends_with(".omp/agent/sessions"));
}

/// 同一目录经符号链接学到第二次也只扫一遍；真正的新目录照加；没有索引解析器的 CLI 不加。
#[test]
fn learned_roots_are_merged_once_per_real_directory() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path();
    let configured = home.join("accounts/a/config/projects");
    let custom = home.join("custom/projects");
    for dir in [&configured, &custom] {
        std::fs::create_dir_all(dir).unwrap();
    }
    let learned =
        |cli: &str, path: &std::path::Path| (cli.to_string(), path.to_string_lossy().into_owned());
    let mut reported = vec![
        learned("claude", &configured),
        learned("claude", &custom),
        learned("gemini", home),
        learned("claude", &home.join("gone/projects")),
    ];
    #[cfg(unix)]
    {
        let alias = home.join("alias");
        std::os::unix::fs::symlink(home.join("custom"), &alias).unwrap();
        reported.push(learned("claude", &alias.join("projects")));
    }
    reported.push(learned("claude", &custom));

    let settings = crate::services::account_dirs::claude_settings(&["~/accounts/*/config"], None);
    let ctx = RootContext::for_home(home).with_extra_account_dirs(settings);
    let roots = collect_scan_roots(&ctx, reported, &[], false);
    let claude: Vec<_> = roots
        .iter()
        .filter(|root| root.cli_tool == "claude")
        .map(|root| root.path.clone())
        .collect();
    assert_eq!(
        claude,
        vec![home.join(".claude/projects"), configured, custom]
    );
    assert!(roots.iter().all(|root| root.cli_tool != "gemini"));
}

fn wsl_root(distro: &str, is_default: bool) -> ScanRoot {
    ScanRoot {
        cli_tool: "codex",
        path: std::path::PathBuf::from("rollouts"),
        source: "wsl",
        wsl_distro: Some(distro.to_string()),
        wsl_default_distro: is_default,
    }
}

fn project(path: &str, name: &str, distro: Option<&str>) -> RegisteredProject {
    RegisteredProject {
        match_path_norm: normalize_path(path),
        project_path_norm: normalize_path(path),
        project_name: name.to_string(),
        workspace_name: "ws".to_string(),
        wsl_distro: distro.map(str::to_string),
    }
}

#[test]
fn workspace_root_sessions_belong_to_the_workspace_but_projects_win() {
    let workspace: crate::models::Workspace = serde_json::from_value(serde_json::json!({
        "id": "w1",
        "name": "sub2api-product",
        "createdAt": "2026-01-01T00:00:00Z",
        "path": "/Users/u/Drive/workspace/sub2api-product",
        "projects": [{ "id": "p1", "path": "/Users/u/Drive/workspace/sub2api-product/api" }],
    }))
    .expect("workspace json");
    let registered = super::registered_projects_for_workspace(&workspace);
    let root = local_root();
    let at_root = match_registered_project(
        &normalize_path("/Users/u/Drive/workspace/sub2api-product"),
        &registered,
        &root,
    )
    .expect("workspace root attributed");
    assert_eq!(at_root.workspace_name, "sub2api-product");
    let in_project = match_registered_project(
        &normalize_path("/Users/u/Drive/workspace/sub2api-product/api/src"),
        &registered,
        &root,
    )
    .expect("project attributed");
    assert_eq!(in_project.project_name, "api");

    let mut broad = workspace.clone();
    broad.path = Some("/".to_string());
    assert_eq!(super::registered_projects_for_workspace(&broad).len(), 1);
}

fn local_root() -> ScanRoot {
    ScanRoot {
        cli_tool: "claude",
        path: std::path::PathBuf::from("projects"),
        source: "local",
        wsl_distro: None,
        wsl_default_distro: false,
    }
}

#[test]
fn drive_mnt_and_unc_forms_share_one_key() {
    let key = normalize_path(r"D:\Foo");
    assert_eq!(normalize_path("/mnt/d/Foo"), key);
    assert_eq!(normalize_path(r"\\wsl.localhost\Ubuntu\mnt\d\foo"), key);
    assert_eq!(
        normalize_path(r"\\wsl.localhost\Ubuntu\home\u\x"),
        normalize_path("/home/u/x")
    );
    assert_ne!(normalize_path("/home/u/Foo"), normalize_path("/home/u/foo"));
}

#[test]
fn wsl_attribution_does_not_cross_distros() {
    let registered = vec![
        project(
            r"\\wsl.localhost\Ubuntu\home\u\x",
            "ubuntu-x",
            Some("Ubuntu"),
        ),
        project(
            r"\\wsl.localhost\Debian\home\u\x",
            "debian-x",
            Some("Debian"),
        ),
    ];
    let cwd = normalize_path("/home/u/x/src");

    let ubuntu = match_registered_project(&cwd, &registered, &wsl_root("Ubuntu", true));
    let debian = match_registered_project(&cwd, &registered, &wsl_root("Debian", false));
    let other = match_registered_project(&cwd, &registered, &wsl_root("Arch", false));

    assert_eq!(ubuntu.map(|p| p.project_name.as_str()), Some("ubuntu-x"));
    assert_eq!(debian.map(|p| p.project_name.as_str()), Some("debian-x"));
    assert!(other.is_none());
}

#[test]
fn project_without_distro_belongs_to_default_distro_only() {
    let registered = vec![project(r"D:\Repo", "repo", None)];
    let cwd = normalize_path("/mnt/d/repo");

    assert!(match_registered_project(&cwd, &registered, &wsl_root("Ubuntu", true)).is_some());
    assert!(match_registered_project(&cwd, &registered, &wsl_root("Debian", false)).is_none());
}

#[test]
fn local_roots_are_not_filtered_by_distro() {
    let registered = vec![project(r"D:\Repo", "repo", Some("Ubuntu"))];
    let local = ScanRoot {
        cli_tool: "claude",
        path: std::path::PathBuf::from("projects"),
        source: "local",
        wsl_distro: None,
        wsl_default_distro: false,
    };
    let cwd = normalize_path(r"d:\repo\sub");
    assert!(match_registered_project(&cwd, &registered, &local).is_some());
}
