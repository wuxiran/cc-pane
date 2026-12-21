//! cc-panes-core 的全部集成测试合并为单个测试二进制（Cargo 惯例 tests/it/）。
//!
//! 原先 tests/ 下每个文件各自链接一个可执行文件，每个都要完整静态链接 cc-panes-core
//! 及其依赖树，链接开销远大于测试本身。新增集成测试请放在 tests/it/<name>.rs 并在
//! 下方登记 `mod`，不要再往 tests/ 根目录放文件（那会重新生成一个独立二进制）。
//!
//! 唯一例外是 tests/runner_launch_ownership.rs，刻意保留为独立二进制：它按端口反查监听
//! 进程并断言归属本进程，而同进程里其他测试 fork 子进程（git/sh/自调用）时，子进程在
//! exec 前的瞬间会继承监听 fd，被反查成「别人的进程」——合并后实测约 1/10 概率失败。
//!
//! 运行单个模块：`cargo test -p cc-panes-core --test it <module>::`

mod chat_fork_worktree;
mod fork_review;
mod fork_review_shapes;
mod git_branch_review;
mod git_conflict_pathspec;
mod git_service_c1;
mod git_service_c2;
mod history_local_paths;
mod history_restore;
mod history_retention;
mod manual_codex_osc_windows;
mod provider_limits;
mod quick_command_service;
mod repository_snapshots;
mod task_queue_dispatcher;
mod task_queue_model;
mod task_queue_repository;
mod task_queue_service;
mod task_verification;
mod terminal_path_link;
mod turn_checkpoints;
mod workspace_migration_safety;
mod workspace_transactions;

/// 子进程自调用测试用：把 `module_path!()`（形如 `it::task_verification`）与函数名
/// 拼成 libtest 的完整测试名（`task_verification::name`），供 `--exact` 过滤。
/// 名字拼错时子进程会「0 个测试、退出码 0」静默通过，所以不要手写模块前缀。
pub(crate) fn test_name(module_path: &str, function: &str) -> String {
    let module = module_path
        .split_once("::")
        .map_or(module_path, |(_, rest)| rest);
    format!("{module}::{function}")
}

/// 项目的机器本地缓存（`<data_dir>/project-cache/<key>/`）在整个测试二进制里指向一个临时
/// 数据目录，测试不写真实的 `~/.cc-panes*`。key 按项目路径区分，各测试的 tempdir 项目互不干扰。
pub(crate) fn isolate_project_cache() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        cc_panes_core::utils::project_dirs::set_machine_cache_data_dir(
            std::env::temp_dir().join(format!("cc-panes-core-it-{}", std::process::id())),
        );
    });
}

/// 项目的 Local History 目录（机器本地缓存里）。
pub(crate) fn history_dir(project: &std::path::Path) -> std::path::PathBuf {
    isolate_project_cache();
    cc_panes_core::utils::project_dirs::machine_cache_entry(project, "history")
}

/// `HistoryFileRepository::open`，先把机器缓存指到临时目录。
pub(crate) fn open_history_repo(
    project: &std::path::Path,
) -> anyhow::Result<cc_panes_core::repository::HistoryFileRepository> {
    isolate_project_cache();
    cc_panes_core::repository::HistoryFileRepository::open(project)
}

/// `HistoryService::new`，先把机器缓存指到临时目录。
pub(crate) fn history_service() -> cc_panes_core::services::HistoryService {
    isolate_project_cache();
    cc_panes_core::services::HistoryService::new()
}
