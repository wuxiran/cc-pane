//! DeepSeek Harness（dsh）实例的 Tauri 命令层
//!
//! 命令层负责把散在各处的注入材料**装配**成一次启动：MCP 端点来自
//! orchestrator manifest、Provider 来自 ProviderService、skills 来自已物化的
//! 托管目录、hooks 二进制来自 `ProjectCliHooksService`。`DshService` 只管
//! 「怎么起一个进程」，不认识这些来源。

use super::dsh_workspace_sync::{DshWorkspaceEntry, TITLE_SEPARATOR};
use crate::utils::AppResult;
use cc_panes_core::models::dsh::{DshEnvironmentInfo, DshInstance, DshLaunchSpec, DshSyncSummary};
use cc_panes_core::models::Workspace;
use cc_panes_core::services::{
    classify_path, DshService, PathStatusKind, ProjectCliHooksService, ProviderService,
    SettingsService, WorkspaceService,
};
use cc_panes_core::utils::{canonical_project_path, orchestrator_manifest, AppPaths};
use std::collections::HashSet;
use std::sync::Arc;
use tauri::State;
use tracing::warn;

/// 组装本次启动的注入材料。
///
/// 每一项都是**可缺失**的：orchestrator 没起来就没有 MCP、没配 Provider 就没有
/// 模型路由、hook 二进制没编出来就没有 hooks。任何一项缺失都只让对应能力消失，
/// 不阻断启动——一个「少了 MCP 但能用」的标签，远好过一个打不开的标签。
fn build_spec(
    app_paths: &AppPaths,
    provider_service: &ProviderService,
    settings: &SettingsService,
    workspaces: &[Workspace],
    project_dir: Option<String>,
    workspace_path: Option<String>,
) -> DshLaunchSpec {
    let mut spec = DshLaunchSpec {
        project_dir,
        workspace_path,
        // 与 Agent Chat 的 dsh 引擎同一个覆盖键（`[cliLaunchers.overrides.dsh]`）。
        executable_override: super::dsh_executable_override(settings),
        ..Default::default()
    };

    // MCP：URL 形状与我们写给其他 CLI 的一致（token 同时进 query 与 header，
    // 这里只有 query——dsh 的 mcp-client 支持 headers，但 URL 已足够鉴权）。
    match orchestrator_manifest::read_endpoint(app_paths.data_dir()) {
        Some((port, token)) => {
            spec.mcp_url = Some(format!("http://127.0.0.1:{port}/mcp?token={token}"));
        }
        None => warn!("orchestrator endpoint unavailable, starting dsh without ccpanes MCP"),
    }

    // Skills：工作空间 / 用户安装 / 内置三层，都已物化好，这里只是指过去。
    let cwd = spec.project_dir.clone().map(std::path::PathBuf::from);
    spec.skill_dirs = super::dsh_skill_dirs(app_paths, workspaces, cwd.as_deref());

    // DSH 路由要把密钥作为环境变量带给子进程：这里读默认账号的密钥（不经过界面）。
    DshService::apply_providers(
        &mut spec,
        &provider_service.list_providers_with_default_secret(),
    );
    spec
}

/// 启动（或复用）托管 home 的 dsh web 实例。
///
/// 所有 dsh 标签共享一个进程（一个 home 只能有一个 web 写者，见 `models::dsh`），
/// API key、插件、工作区登记与会话历史因此在全部工作空间之间共享。
/// `project_dir` / `workspace_path` 只用于挑 skill 目录。
// Tauri 命令的参数就是注入的 State，拆结构体反而要改前端调用约定。
#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub async fn start_dsh_instance(
    tab_id: String,
    project_dir: Option<String>,
    workspace_path: Option<String>,
    service: State<'_, Arc<DshService>>,
    provider_service: State<'_, Arc<ProviderService>>,
    // Arc<AppPaths> 而非 AppPaths：lib.rs 管进去的就是 Arc（`.manage(app_paths)`
    // 那个变量是 `Arc::new(AppPaths::new(..))`）。类型对不上时 `cargo check`
    // 照样过——Tauri 的 State 解析在**运行时**，只有真点一次才会报
    // 「state not managed for field」。
    app_paths: State<'_, Arc<AppPaths>>,
    workspace_service: State<'_, Arc<WorkspaceService>>,
    settings: State<'_, Arc<SettingsService>>,
) -> AppResult<DshInstance> {
    let workspace_list = workspace_service.list_workspaces().unwrap_or_default();
    let mut spec = build_spec(
        &app_paths,
        &provider_service,
        &settings,
        &workspace_list,
        project_dir,
        workspace_path,
    );

    // hooks 走「尽力而为」：二进制找不到就不注入。真正的降级在 DshService::start
    // 里——那里还要处理「桥装不上」的情况。
    match ProjectCliHooksService::get_hook_binary_path() {
        Ok(binary) => {
            if let Err(error) = service.apply_hooks(&mut spec, &binary) {
                warn!(%error, "failed to write dsh hooks config, starting without hooks");
            }
        }
        Err(error) => warn!(%error, "hook binary unavailable, starting dsh without hooks"),
    }

    let service = service.inner().clone();
    // 启动前要同步（可能跑 pnpm）、要等 dsh 打印地址：都是阻塞活。
    let instance = tauri::async_runtime::spawn_blocking(move || service.start(&tab_id, &spec))
        .await
        .map_err(|e| e.to_string())??;

    // 起来之后把 CC-Panes 的项目推进它的工作区列表——dsh 的输入框在选定
    // 工作区之前是禁用的（占位文案「选择一个工作区开始」），不推的话用户
    // 每开一个实例都要手动添加一遍自己早就在 CC-Panes 里维护好的项目。
    //
    // 幂等且尽力而为：`workspace.create` 对同一路径只建一条记录，失败只记日志。
    let entries = all_active_entries(&workspace_service);
    if !entries.is_empty() {
        let launch_url = instance.url.clone();
        tauri::async_runtime::spawn(async move {
            super::dsh_workspace_sync::push_workspaces(launch_url, entries).await;
        });
    }

    Ok(instance)
}

/// **全部**工作空间下活跃（未归档）的条目，按 CC-Panes 的工作空间分组顺序返回。
///
/// dsh 的「工作区」只是「一个目录 + 一个标题」，没有分组层级；CC-Panes 的
/// 工作空间是「一组项目」。为了让 dsh 的下拉里也能分清谁属于哪个工作空间：
/// - 每个工作空间若配置了根目录，先推一条「工作空间本身」，标题就是工作空间名；
/// - 其下每个项目推一条，标题是「工作空间 · 项目」；
/// - 顺序与 CC-Panes 侧栏一致，同一工作空间的条目挨在一起。
///
/// 推全部而非「当前工作空间」的那一份：dsh 的工作区列表是用户在它自己 UI 里
/// 挑项目的地方，而用户的心智模型是「CC-Panes 里维护好的项目就该在这儿」。
/// 附带的好处是不依赖前端常常传不下来的 `workspace_path`。
///
/// 三条过滤规矩：
/// - 归档的工作空间 / 项目不推：`archivedAt` 是逻辑删除标记。
/// - 路径判定必须过 `classify_path`，不能裸 `Path::exists()`：注册路径可能是
///   `/mnt/d/...` 或 `\\wsl.localhost\...` 形式，裸判会把合法路径误杀。
/// - `Unverifiable` 一律**保留**（SSH 项目、WSL 发行版没运行）——它表示
///   「现在看不到」而非「不存在」。
fn all_active_entries(workspace_service: &WorkspaceService) -> Vec<DshWorkspaceEntry> {
    let Ok(workspaces) = workspace_service.list_workspaces() else {
        return Vec::new();
    };
    active_entries_of(workspaces)
}

/// 路径的最后一段（兼容 `/` 与 `\\`），取不到时退回整条路径。
fn last_segment(path: &str) -> &str {
    path.trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .filter(|segment| !segment.is_empty())
        .unwrap_or(path)
}

/// `all_active_entries` 的纯函数内核，便于测试过滤、去重、分组与标题规矩。
fn active_entries_of(workspaces: Vec<Workspace>) -> Vec<DshWorkspaceEntry> {
    let mut seen = HashSet::new();
    let mut entries = Vec::new();
    let mut skipped_missing = 0usize;

    for workspace in workspaces {
        if workspace.archived_at.is_some() {
            continue;
        }
        let group = workspace
            .alias
            .as_deref()
            .map(str::trim)
            .filter(|alias| !alias.is_empty())
            .unwrap_or(&workspace.name)
            .to_string();

        // 工作空间根目录：让用户能在 dsh 里对整个工作空间开会话。
        if let Some(root) = workspace.path.as_deref().filter(|p| !p.trim().is_empty()) {
            if classify_path(root, false) != PathStatusKind::Missing {
                // 同一个仓库可能在多处注册、形态还可能不同（Windows / `/mnt` / UNC）。
                // 按规范化身份去重，先到先得——根目录排在项目前面，所以「项目恰好
                // 就是根目录」时保留的是工作空间那一条。
                let key = canonical_project_path(root).to_lowercase();
                if seen.insert(key) {
                    entries.push(DshWorkspaceEntry {
                        path: root.to_string(),
                        title: group.clone(),
                    });
                }
            }
        }

        for project in workspace.projects {
            if project.archived_at.is_some() {
                continue;
            }
            if classify_path(&project.path, project.ssh.is_some()) == PathStatusKind::Missing {
                skipped_missing += 1;
                continue;
            }
            let key = canonical_project_path(&project.path).to_lowercase();
            if !seen.insert(key) {
                continue;
            }
            let name = project
                .alias
                .as_deref()
                .map(str::trim)
                .filter(|alias| !alias.is_empty())
                .unwrap_or_else(|| last_segment(&project.path))
                .to_string();
            entries.push(DshWorkspaceEntry {
                title: format!("{group}{TITLE_SEPARATOR}{name}"),
                path: project.path,
            });
        }
    }

    if skipped_missing > 0 {
        // 静默跳过会让用户以为「注入漏了」。路径失效多半是删了 worktree 而
        // 项目记录没回收（写入自动化、删除手动化的单向流）。
        warn!(
            skipped_missing,
            "skipped dsh workspace injection for projects whose path no longer exists"
        );
    }
    entries
}

#[tauri::command]
pub fn stop_dsh_instance(tab_id: String, service: State<'_, Arc<DshService>>) -> AppResult<bool> {
    service.inner().stop(&tab_id).map_err(|e| e.into())
}

/// dsh 是否可用、是否探测到用户自己的 dsh 环境、关联与否（前端据此决定
/// 要不要弹一次性的「复制进 CC-Panes？」询问，以及新标签页要不要显示 dsh 入口）。
#[tauri::command]
pub async fn get_dsh_environment(
    service: State<'_, Arc<DshService>>,
    settings: State<'_, Arc<SettingsService>>,
) -> AppResult<DshEnvironmentInfo> {
    let service = service.inner().clone();
    let executable = super::dsh_executable_override(&settings);
    tauri::async_runtime::spawn_blocking(move || {
        let availability =
            cc_panes_core::services::dsh_service::resolve_dsh_command(executable.as_deref());
        let (user_home, link) = service.link_status();
        DshEnvironmentInfo {
            available: availability.is_ok(),
            unavailable_reason: availability.err(),
            user_home: user_home.map(|p| p.to_string_lossy().into_owned()),
            link,
            managed_home: service.managed_home().to_string_lossy().into_owned(),
        }
    })
    .await
    .map_err(|e| e.to_string().into())
}

/// 关联用户的 dsh 环境：复制进托管 home，之后双向同步。
#[tauri::command]
pub async fn link_dsh_environment(
    service: State<'_, Arc<DshService>>,
) -> AppResult<DshSyncSummary> {
    let service = service.inner().clone();
    tauri::async_runtime::spawn_blocking(move || service.link_user_home())
        .await
        .map_err(|e| e.to_string())?
        .map_err(Into::into)
}

/// 用户拒绝关联：记住，不再询问（设置里仍可手动关联）。
#[tauri::command]
pub fn decline_dsh_environment(service: State<'_, Arc<DshService>>) -> AppResult<()> {
    service.decline_user_home().map_err(Into::into)
}

#[tauri::command]
pub fn list_dsh_instances(service: State<'_, Arc<DshService>>) -> AppResult<Vec<DshInstance>> {
    Ok(service.list())
}

#[tauri::command]
pub fn get_dsh_instance(
    tab_id: String,
    service: State<'_, Arc<DshService>>,
) -> AppResult<Option<DshInstance>> {
    Ok(service.get(&tab_id))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 用 serde 构造夹具而非逐字段填：Workspace 有二十来个字段且还在长，
    /// 手写结构体字面量会让每次加字段都打挂这里的测试。
    fn workspace(name: &str, archived: bool, projects: serde_json::Value) -> Workspace {
        let mut value = serde_json::json!({
            "id": name,
            "name": name,
            "createdAt": "2026-08-14T00:00:00Z",
            "projects": projects,
        });
        if archived {
            value["archivedAt"] = serde_json::json!("2026-08-14T00:00:00Z");
        }
        serde_json::from_value(value).expect("workspace fixture")
    }

    fn project(id: &str, path: &str) -> serde_json::Value {
        serde_json::json!({ "id": id, "path": path, "alias": null })
    }

    fn paths_of(workspaces: Vec<Workspace>) -> Vec<String> {
        active_entries_of(workspaces)
            .into_iter()
            .map(|entry| entry.path)
            .collect()
    }

    fn archived_project(id: &str, path: &str) -> serde_json::Value {
        let mut v = project(id, path);
        v["archivedAt"] = serde_json::json!("2026-08-14T00:00:00Z");
        v
    }

    /// 真实存在的目录。不能拿仓库里的相对路径充数：`cargo test` 的进程 cwd 是
    /// **包目录**（src-tauri/）而非仓库根，`classify_path` 会把它判成 Missing
    /// 然后过滤掉，测试就变成在验证「什么都收不到」。
    fn real_dir(root: &tempfile::TempDir, name: &str) -> String {
        let dir = root.path().join(name);
        std::fs::create_dir_all(&dir).unwrap();
        dir.to_string_lossy().to_string()
    }

    /// 跨**全部**工作空间收集，而不是只收当前那一个——这正是方案 2 的目的。
    /// 旧实现按 workspace_path 只 `.find()` 一个工作空间，其余项目永远推不出去。
    #[test]
    fn collects_projects_across_every_workspace() {
        let root = tempfile::tempdir().unwrap();
        let a = real_dir(&root, "alpha");
        let b = real_dir(&root, "beta");
        let paths = paths_of(vec![
            workspace("one", false, serde_json::json!([project("p1", &a)])),
            workspace("two", false, serde_json::json!([project("p2", &b)])),
        ]);
        assert_eq!(paths.len(), 2, "两个工作空间的项目都要收进来");
    }

    /// 归档的工作空间与归档的项目都不推：`archivedAt` 是逻辑删除标记，
    /// 推过去等于在 dsh 侧把用户已经收起来的东西复活一遍。
    #[test]
    fn archived_workspaces_and_projects_are_skipped() {
        let root = tempfile::tempdir().unwrap();
        let live = real_dir(&root, "live");
        let other = real_dir(&root, "other");
        let paths = paths_of(vec![
            workspace(
                "archived-ws",
                true,
                serde_json::json!([project("p1", &live)]),
            ),
            workspace(
                "live-ws",
                false,
                serde_json::json!([archived_project("p2", &other), project("p3", &live)]),
            ),
        ]);
        assert_eq!(paths, vec![live]);
    }

    /// 同一个仓库在多个工作空间各注册一次时只推一条，否则 dsh 的工作区列表里
    /// 会出现看着一模一样的重复条目。
    #[test]
    fn duplicate_registrations_collapse_to_one_entry() {
        let root = tempfile::tempdir().unwrap();
        let same = real_dir(&root, "same");
        let paths = paths_of(vec![
            workspace("one", false, serde_json::json!([project("p1", &same)])),
            workspace("two", false, serde_json::json!([project("p2", &same)])),
        ]);
        assert_eq!(paths.len(), 1);
    }

    /// 回归守卫：只丢弃**确定不存在**的路径，无法验证的必须保留。
    ///
    /// SSH 项目与「WSL 发行版没运行」都判为 Unverifiable。顺手把它们一起丢掉，
    /// 用户会发现自己的远程项目莫名其妙没被注入，且没有任何报错。
    #[test]
    fn missing_paths_are_dropped_but_unverifiable_ones_are_kept() {
        let mut ssh = project("ssh", "/remote/repo");
        ssh["ssh"] = serde_json::json!({ "host": "example", "remotePath": "/remote/repo" });

        let paths = paths_of(vec![workspace(
            "one",
            false,
            serde_json::json!([project("gone", "D:/definitely/not/here"), ssh]),
        )]);

        assert_eq!(
            paths,
            vec!["/remote/repo".to_string()],
            "确定不存在的丢弃，无法验证的保留"
        );
    }

    /// dsh 的下拉只有一层：标题必须带上工作空间名，用户才分得清
    /// 「这个项目属于哪个工作空间」。别名优先于目录名。
    #[test]
    fn titles_carry_the_workspace_name() {
        let root = tempfile::tempdir().unwrap();
        let a = real_dir(&root, "repo-a");
        let b = real_dir(&root, "repo-b");
        let mut aliased = project("p2", &b);
        aliased["alias"] = serde_json::json!("后台");
        let mut ws = workspace(
            "宝管家",
            false,
            serde_json::json!([project("p1", &a), aliased]),
        );
        ws.alias = Some("  ".to_string()); // 空白别名不算
        let titles: Vec<String> = active_entries_of(vec![ws])
            .into_iter()
            .map(|entry| entry.title)
            .collect();
        assert_eq!(titles, vec!["宝管家 · repo-a", "宝管家 · 后台"]);
    }

    /// 配了根目录的工作空间先推一条「工作空间本身」，其项目紧随其后；
    /// 项目恰好就是根目录时只留工作空间那一条。
    #[test]
    fn workspace_root_comes_first_and_absorbs_an_identical_project() {
        let root = tempfile::tempdir().unwrap();
        let ws_root = real_dir(&root, "ws");
        let inner = real_dir(&root, "ws/inner");
        let other = real_dir(&root, "elsewhere");
        let mut one = workspace(
            "one",
            false,
            serde_json::json!([project("same", &ws_root), project("inner", &inner)]),
        );
        one.path = Some(ws_root.clone());
        let two = workspace("two", false, serde_json::json!([project("o", &other)]));
        let entries = active_entries_of(vec![one, two]);
        let got: Vec<(&str, &str)> = entries
            .iter()
            .map(|entry| (entry.path.as_str(), entry.title.as_str()))
            .collect();
        assert_eq!(
            got,
            vec![
                (ws_root.as_str(), "one"),
                (inner.as_str(), "one · inner"),
                (other.as_str(), "two · elsewhere"),
            ]
        );
    }

    #[test]
    fn last_segment_handles_both_separators() {
        assert_eq!(last_segment("/a/b/repo/"), "repo");
        assert_eq!(last_segment(r"D:\code\repo"), "repo");
        assert_eq!(last_segment("/"), "/");
    }
}
