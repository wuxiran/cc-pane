//! 随包内容与界面插件：插件目录、旧数据导出、hook 升级、内置配置与技能物化。

use super::services::CoreServices;
use crate::repository::Database;
use crate::services::{
    self, ProjectCliHooksService, ProjectService, SettingsService, TerminalService,
};
use crate::utils::AppPaths;
use std::path::PathBuf;
use std::sync::Arc;
use tauri::Manager;
use tracing::{info, warn};

/// 把旧表 / 旧设置导给插件时的数据来源。
pub(super) struct LegacyPluginSources {
    db_for_plugins: Arc<Database>,
    config_path_for_plugins: PathBuf,
    wallpapers_dir_for_plugins: PathBuf,
}

impl LegacyPluginSources {
    pub(super) fn new(core: &CoreServices) -> Self {
        Self {
            db_for_plugins: core.db.clone(),
            config_path_for_plugins: core.settings_service.config_path().to_path_buf(),
            wallpapers_dir_for_plugins: core.app_paths.wallpapers_dir(),
        }
    }
}

/// 界面插件（docs/101）：已装的在 <data_dir>/plugins，示例随包在 resources/plugins
pub(super) fn install_ui_plugins(app: &tauri::App, legacy: LegacyPluginSources) {
    let LegacyPluginSources {
        db_for_plugins,
        config_path_for_plugins,
        wallpapers_dir_for_plugins,
    } = legacy;
    let paths = app.state::<Arc<AppPaths>>();
    let plugins_dir = paths.plugins_dir();
    let plugin_data_dir = paths.plugin_data_dir();
    let examples = app
        .path()
        .resource_dir()
        .ok()
        .map(|dir| dir.join("resources").join("plugins"));
    app.manage(Arc::new(cc_panes_core::services::PluginService::new(
        plugins_dir,
        examples,
        plugin_data_dir.clone(),
    )));
    // 短剧制作台改成插件：旧表有数据且还没导过时，导给 drama-studio 插件（不删表）
    let db = db_for_plugins.clone();
    let spawned = std::thread::Builder::new()
        .name("plugin-legacy-export".into())
        .spawn(move || {
            let result = db.connection().and_then(|conn| {
                cc_panes_core::services::plugin_legacy_drama::export_legacy_drama(
                    &conn,
                    &plugin_data_dir,
                )
            });
            if let Err(err) = result {
                warn!(%err, "plugin: legacy drama export failed");
            }
            // 动态壁纸改成插件：同理把配了的视频 / 音乐和设置交给 live-wallpaper 插件（只复制不删）
            if let Err(err) =
                cc_panes_core::services::plugin_legacy_wallpaper::export_legacy_wallpaper(
                    &config_path_for_plugins,
                    &wallpapers_dir_for_plugins,
                    &plugin_data_dir,
                )
            {
                warn!(%err, "plugin: legacy wallpaper export failed");
            }
        });
    if let Err(err) = spawned {
        warn!(%err, "plugin: failed to spawn legacy export thread");
    }
}

/// 告诉终端与 ACP 会话随包资源目录在哪。
pub(super) fn remember_resource_dir(app: &tauri::App) {
    if let Ok(resource_dir) = app.path().resource_dir() {
        // daemon 进程拿不到资源目录：记进进程级槽位，daemon 客户端随创建请求带过去
        // （docs/110 批 1，可移植技能提示词 / 托管 Pi 技能发布依赖它）。
        cc_panes_core::services::sidecar_resource::remember_process_resource_dir(&resource_dir);
        app.state::<Arc<TerminalService>>()
            .set_sidecar_resource_dir(resource_dir.clone());
        // ACP 聊天会话的 CC_PANES_CTL 注入 / http MCP 降级 stdio 同靠此目录解析 ctl。
        app.state::<Arc<services::AcpChatService>>()
            .set_sidecar_resource_dir(resource_dir);
    }
}

/// 升级已注入项目的旧格式 hook 命令（不会给未注入项目新增 hook）
pub(super) fn upgrade_project_hooks(app: &tauri::App) {
    let project_service = app.state::<Arc<ProjectService>>();
    let hooks_service = app.state::<Arc<ProjectCliHooksService>>();
    match project_service.list_projects() {
        Ok(projects) => {
            for project in projects {
                match hooks_service.upgrade_existing_project_hooks(&project.path) {
                    Ok(count) if count > 0 => info!(
                        project = %project.path,
                        tools = count,
                        "[cli-hooks] upgraded guarded hook commands"
                    ),
                    Ok(_) => {}
                    Err(error) => warn!(
                        project = %project.path,
                        error = %error,
                        "[cli-hooks] startup hook upgrade skipped"
                    ),
                }
            }
        }
        Err(error) => warn!(
            error = %error,
            "[cli-hooks] unable to list projects for startup hook upgrade"
        ),
    }
}

/// 提取打包的 .claude/ 配置到数据目录（Release 模式）
pub(super) fn extract_bundled_content(app: &tauri::App) {
    let paths = app.state::<Arc<AppPaths>>();
    match app.path().resource_dir() {
        Ok(resource_dir) => {
            let t_extract = std::time::Instant::now();
            paths.extract_bundled_claude_config(&resource_dir);
            info!(
                "[boot] bundled config extraction took {}ms",
                t_extract.elapsed().as_millis()
            );

            // ---- 物化内置 Skill 到 CC-Panes 自己的目录 ----
            // 只写 <data_dir>/skills/builtin，各 CLI 在启动时按会话挂载
            // （Claude `--plugin-dir` / Codex 项目 `.agents/skills` 链接），
            // 用户的 ~/.claude 与 ~/.codex 零写入。
            let t_skill = std::time::Instant::now();
            let registry = app.state::<Arc<cc_cli_adapters::CliToolRegistry>>();
            // 门控 skill（如 heavy-run）按当前设置决定是否物化；设置保存时同一入口重物化。
            match services::bundled_skills::materialize_bundled_skills(
                &resource_dir,
                &paths,
                &app.state::<Arc<SettingsService>>().get_settings(),
                env!("CARGO_PKG_VERSION"),
            ) {
                Ok(written) => info!(
                    "[boot] materialized {} bundled skills into {} ({}ms)",
                    written.len(),
                    paths.builtin_skills_dir().display(),
                    t_skill.elapsed().as_millis()
                ),
                // 物化失败 = 本次启动的会话拿不到内置 skill。必须可见，
                // 不能静默——否则表现为「skill 悄悄全没了」且无任何线索。
                Err(error) => warn!(
                    "[boot] failed to materialize bundled skills into {}: {}",
                    paths.builtin_skills_dir().display(),
                    error
                ),
            }

            // ---- 一次性回收旧版本写进用户 CLI Home 的残留 ----
            // 只删内容哈希能证明是我们历史发布物的文件；用户手改过的、
            // 自建的同前缀 skill 一律保留（见 default_skill_service 顶部说明）。
            let report_path = paths
                .skills_dir()
                .join(cc_panes_core::services::LEGACY_CLEANUP_REPORT_FILE_NAME);
            let svc = cc_panes_core::services::DefaultSkillService::new(
                services::bundled_skills::bundled_templates_dir(&resource_dir),
            );
            match svc.cleanup_legacy_injected_once(registry.inner(), &report_path) {
                Ok(Some(report)) => info!(
                    "[boot] legacy skill cleanup: removed {}, preserved {}, failed {}",
                    report.removed.len(),
                    report.preserved.len(),
                    report.failed.len()
                ),
                Ok(None) => {}
                Err(error) => {
                    warn!("[boot] legacy skill cleanup failed: {}", error)
                }
            }
        }
        Err(e) => {
            tracing::warn!(
                "[setup] Failed to resolve resource_dir, skill injection skipped: {}",
                e
            );
        }
    }
}
