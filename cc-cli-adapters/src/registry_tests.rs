use super::*;
use crate::{CliAdapterContext, CliCommandResult, CliDescriptor, SkillDeliveryMode};
use anyhow::Result;
use std::time::{Duration, Instant};

/// 检测要睡一会儿的假适配器：记录被检测的次数。
struct SlowAdapter {
    info: CliToolInfo,
    capabilities: CliToolCapabilities,
    installed: bool,
    calls: std::sync::atomic::AtomicUsize,
}

impl SlowAdapter {
    fn new(id: &str, installed: bool) -> Self {
        Self {
            info: CliToolInfo {
                id: id.to_string(),
                ..CliToolInfo::default()
            },
            capabilities: CliToolCapabilities::default(),
            installed,
            calls: std::sync::atomic::AtomicUsize::new(0),
        }
    }
}

impl CliToolAdapter for SlowAdapter {
    fn descriptor(&self) -> &'static CliDescriptor {
        &crate::claude::DESCRIPTOR
    }

    fn info(&self) -> &CliToolInfo {
        &self.info
    }
    fn capabilities(&self) -> &CliToolCapabilities {
        &self.capabilities
    }
    fn build_command(&self, _ctx: &CliAdapterContext) -> Result<CliCommandResult> {
        anyhow::bail!("not used")
    }
    fn detect(&self) -> CliToolInfo {
        self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(200));
        CliToolInfo {
            installed: self.installed,
            ..self.info.clone()
        }
    }
}

#[test]
fn detect_all_runs_in_parallel_keeps_order_and_rechecks_missing_tools() {
    let adapters: Vec<Arc<SlowAdapter>> = [("a", true), ("b", false), ("c", true), ("d", true)]
        .into_iter()
        .map(|(id, installed)| Arc::new(SlowAdapter::new(id, installed)))
        .collect();
    let mut registry = CliToolRegistry::new();
    for adapter in &adapters {
        registry.register(adapter.clone());
    }
    let started = Instant::now();
    let infos = registry.detect_all();
    let elapsed = started.elapsed();
    let ids: Vec<&str> = infos.iter().map(|info| info.id.as_str()).collect();
    assert_eq!(ids, ["a", "b", "c", "d"]);
    // 串行要 4×200ms + 补测 200ms；并行一轮 + 补测约 400ms
    assert!(elapsed < Duration::from_millis(800), "took {elapsed:?}");
    let calls: Vec<usize> = adapters
        .iter()
        .map(|adapter| adapter.calls.load(std::sync::atomic::Ordering::SeqCst))
        .collect();
    // 报 not found 的工具串行补测一次，已装的不重测
    assert_eq!(calls, [1, 2, 1, 1]);
}

#[test]
fn builtin_registry_matches_desktop_adapter_set() {
    let registry = CliToolRegistry::with_builtin_adapters();
    let ids = registry
        .list_tools()
        .into_iter()
        .map(|tool| tool.id.as_str())
        .collect::<Vec<_>>();

    assert_eq!(
        ids,
        vec![
            "claude",
            "codex",
            "gemini",
            "kimi",
            "opencode",
            "cursor",
            "grok",
            "pi",
            "omp",
            "jcode",
            "antigravity",
            "kiro",
            "fx",
            "muse",
            "freehand"
        ]
    );
    assert!(registry.get("claude").is_some());
    assert!(registry.get("codex").is_some());
    assert!(registry.get("opencode").unwrap().can_report_task_result());
    // docs/110 批 2：gemini 经项目 `.gemini/settings.json` 拿到 ccpanes MCP，能回报结果
    assert!(registry.get("gemini").unwrap().can_report_task_result());
    assert!(registry.get("pi").unwrap().can_report_task_result());
    // omp shares Pi's CLI surface but not its structured RPC wiring yet.
    assert!(!registry.get("omp").unwrap().can_report_task_result());
}

#[test]
fn builtin_adapters_derive_portable_skill_delivery_modes() {
    let registry = CliToolRegistry::with_builtin_adapters();

    assert_eq!(
        registry.get("claude").unwrap().skill_delivery_modes(),
        vec![
            SkillDeliveryMode::NativeCommand,
            SkillDeliveryMode::NativeSkill,
            SkillDeliveryMode::SessionPrompt,
        ]
    );
    assert_eq!(
        registry.get("codex").unwrap().skill_delivery_modes(),
        vec![
            SkillDeliveryMode::NativeSkill,
            SkillDeliveryMode::SessionPrompt
        ]
    );
    assert_eq!(
        registry.get("opencode").unwrap().skill_delivery_modes(),
        vec![SkillDeliveryMode::SessionPrompt]
    );
    assert!(registry
        .get("gemini")
        .unwrap()
        .skill_delivery_modes()
        .is_empty());
}
