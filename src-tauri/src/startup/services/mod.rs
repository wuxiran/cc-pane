//! 启动时按依赖顺序创建全部服务，并登记为 Tauri 托管状态。

mod domain;
mod foundation;
mod managed_state;
mod runtime;

pub(super) use foundation::CoreServices;
pub(super) use managed_state::manage_services;

use super::boot_log::BootLog;
use domain::{
    create_project_services, create_task_services, create_tool_services, ProjectServices,
    TaskServices, ToolServices,
};
use foundation::{create_core_services, create_repositories, Repositories};
use runtime::{
    create_device_services, create_runtime_services, create_terminal_services, DeviceServices,
    RuntimeServices, TerminalServices,
};

/// 全部服务，按创建先后分组；后一组只依赖前面的组。
pub(crate) struct AppServices {
    pub(super) core: CoreServices,
    pub(super) repos: Repositories,
    pub(super) tasks: TaskServices,
    pub(super) projects: ProjectServices,
    pub(super) tools: ToolServices,
    pub(super) terminal: TerminalServices,
    pub(super) devices: DeviceServices,
    pub(super) runtime: RuntimeServices,
}

/// 创建顺序即副作用顺序（迁移、清理、后台线程都在各组里），不要重排。
pub(crate) fn create_services(boot: &mut BootLog) -> AppServices {
    let core = create_core_services(boot);
    let repos = create_repositories(&core);
    let tasks = create_task_services(&core, &repos);
    let projects = create_project_services(&core, &repos, &tasks);
    let tools = create_tool_services(&core, &projects);
    let terminal = create_terminal_services(boot, &core, &tasks, &projects, &tools);
    let devices = create_device_services(&core, &repos, &tasks, &terminal);
    let runtime = create_runtime_services(boot, &core);
    // 远程会话结束 / 设备移除时吊销编排访客令牌（core 不依赖编排，经回调接上）。
    devices
        .remote_session_router
        .set_release_hook(runtime.orchestrator_service.clone());
    AppServices {
        core,
        repos,
        tasks,
        projects,
        tools,
        terminal,
        devices,
        runtime,
    }
}
