//! Orchestrator Bearer 令牌的共享句柄：类型在 `cc_panes_orchestrator::token`（docs/123 S6），
//! 这里只留依赖 `OrchestratorService` 的轮换测试。

pub use cc_panes_orchestrator::token::OrchestratorToken;

#[cfg(test)]
#[path = "orchestrator_token_tests.rs"]
mod tests;
