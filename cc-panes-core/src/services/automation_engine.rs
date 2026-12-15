//! One-shot ACP conversations shared by desktop and daemon automations.
use crate::events::EventEmitter;
use crate::services::{
    acp_engine::{ccpanes_mcp_servers, desktop_required, engine_spec, resolve_engine_launch},
    automation_service::{AutomationDef, AutomationEngine},
    AcpChatService, AcpLaunchSpec, AUTO_APPROVE_ALL,
};
use crate::utils::{AppError, AppPaths, AppResult};
use futures_util::future::BoxFuture;
use serde_json::json;
use std::sync::Arc;

/// Desktop-specific provider choice and environment. A daemon must not silently
/// start a DSH process under a different provider or home directory.
pub trait PrepareDsh: Send + Sync {
    fn prepare<'a>(&'a self, spec: &'a mut AcpLaunchSpec) -> BoxFuture<'a, AppResult<()>>;
}

pub struct AcpAutomationEngine {
    pub paths: Arc<AppPaths>,
    pub acp: Arc<AcpChatService>,
    pub events: Arc<dyn EventEmitter>,
    pub dsh: Option<Arc<dyn PrepareDsh>>,
}

impl AutomationEngine for AcpAutomationEngine {
    fn validate(&self, engine: &str) -> AppResult<()> {
        engine_spec(&self.paths, engine).map(|_| ())
    }

    fn supports(&self, engine: &str) -> bool {
        !desktop_required(engine) || self.dsh.is_some()
    }

    fn execute<'a>(
        &'a self,
        chat: &'a str,
        def: &'a AutomationDef,
    ) -> BoxFuture<'a, AppResult<String>> {
        Box::pin(async move {
            if !self.supports(&def.engine_id) {
                return Err(AppError::coded(
                    "AUTOMATION_DESKTOP_REQUIRED",
                    "This engine requires desktop preparation",
                ));
            }
            let engine = engine_spec(&self.paths, &def.engine_id)?;
            let mut spec = resolve_engine_launch(&engine, &def.cwd)?;
            spec.mcp_servers = ccpanes_mcp_servers(&self.paths, chat);
            if engine.id == "dsh" {
                self.dsh
                    .as_ref()
                    .ok_or_else(|| {
                        AppError::coded(
                            "AUTOMATION_DESKTOP_REQUIRED",
                            "DSH requires the desktop launch environment",
                        )
                    })?
                    .prepare(&mut spec)
                    .await?;
            }
            if def.auto_approve {
                spec.auto_approve_kinds = vec![AUTO_APPROVE_ALL.to_string()];
            }
            self.acp
                .start(self.events.clone(), chat.to_owned(), spec)
                .await?;
            self.acp
                .prompt_and_wait(chat, vec![json!({"type":"text", "text":def.prompt})])
                .await
        })
    }

    fn stop<'a>(&'a self, chat: &'a str) -> BoxFuture<'a, AppResult<()>> {
        Box::pin(self.acp.stop(chat))
    }
}
