//! Both hosts serve the same HTTP protocol. Desktop reaping uses the long-lived app runtime.
pub use super::heavy_job_relay::desktop_router;
pub use cc_panes_core::services::{
    heavy_job_environment::AppHeavyJobEnvironment, heavy_job_runtime::DisabledHeavyJobEnvironment,
};
pub use cc_panes_orchestrator::heavy_jobs::{router, HeavyJobGateState};

pub fn spawn_reaper(gate: &HeavyJobGateState) {
    gate.start_reaper(|future| {
        tauri::async_runtime::spawn(future);
    });
}
#[cfg(test)]
#[path = "heavy_job_routes_tests.rs"]
mod tests;
