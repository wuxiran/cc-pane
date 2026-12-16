//! CLI 工具注册表

use crate::{
    AntigravityAdapter, ClaudeAdapter, CliToolAdapter, CliToolCapabilities, CliToolInfo,
    CodexAdapter, CursorAdapter, FreehandAdapter, FxAdapter, GeminiAdapter, GrokAdapter,
    InjectionProfile, JcodeAdapter, KimiAdapter, KiroAdapter, MuseAdapter, OmpAdapter,
    OpenCodeAdapter, PiAdapter,
};
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

// ============ Registry ============

/// 进程内共享的内置适配器表，供拿不到注入实例的纯查询使用。
pub fn builtin_registry() -> &'static CliToolRegistry {
    static REGISTRY: OnceLock<CliToolRegistry> = OnceLock::new();
    REGISTRY.get_or_init(CliToolRegistry::with_builtin_adapters)
}

/// CLI 工具注册表
pub struct CliToolRegistry {
    adapters: HashMap<String, Arc<dyn CliToolAdapter>>,
    order: Vec<String>,
}

impl CliToolRegistry {
    pub fn new() -> Self {
        Self {
            adapters: HashMap::new(),
            order: Vec::new(),
        }
    }

    pub fn with_builtin_adapters() -> Self {
        let mut registry = Self::new();
        registry.register(Arc::new(ClaudeAdapter::new()));
        registry.register(Arc::new(CodexAdapter::new()));
        registry.register(Arc::new(GeminiAdapter::new()));
        registry.register(Arc::new(KimiAdapter::new()));
        registry.register(Arc::new(OpenCodeAdapter::new()));
        registry.register(Arc::new(CursorAdapter::new()));
        registry.register(Arc::new(GrokAdapter::new()));
        registry.register(Arc::new(PiAdapter::new()));
        registry.register(Arc::new(OmpAdapter::new()));
        registry.register(Arc::new(JcodeAdapter::new()));
        registry.register(Arc::new(AntigravityAdapter::new()));
        // 终端 CLI：裸启动 + 保守能力位（见各适配器模块头）
        registry.register(Arc::new(KiroAdapter::new()));
        registry.register(Arc::new(FxAdapter::new()));
        registry.register(Arc::new(MuseAdapter::new()));
        // Freehand（Microsoft Research）：Provider / effort / resume / 技能链接，无 MCP（docs/118）
        registry.register(Arc::new(FreehandAdapter::new()));
        registry
    }

    /// 注册一个适配器（id 从 adapter.info().id 取得）
    pub fn register(&mut self, adapter: Arc<dyn CliToolAdapter>) {
        let id = adapter.info().id.clone();
        if !self.order.contains(&id) {
            self.order.push(id.clone());
        }
        self.adapters.insert(id, adapter);
    }

    /// 按 id 查找适配器
    pub fn get(&self, id: &str) -> Option<&Arc<dyn CliToolAdapter>> {
        self.adapters.get(id)
    }

    /// 按注册顺序遍历适配器
    pub fn adapters(&self) -> impl Iterator<Item = &Arc<dyn CliToolAdapter>> {
        self.order.iter().filter_map(|id| self.adapters.get(id))
    }

    /// 列出所有工具的元信息（保持注册顺序）
    pub fn list_tools(&self) -> Vec<&CliToolInfo> {
        self.order
            .iter()
            .filter_map(|id| self.adapters.get(id).map(|a| a.info()))
            .collect()
    }

    /// 所有工具的注入能力描述（docs/110 批 0），按 CLI id 排序。
    pub fn injection_profiles(&self) -> BTreeMap<String, InjectionProfile> {
        self.adapters
            .iter()
            .map(|(id, adapter)| (id.clone(), adapter.injection_profile()))
            .collect()
    }

    /// 某个 CLI 的注入能力描述；未注册（含 `none`）按「不支持任何注入」处理。
    pub fn injection_profile(&self, id: &str) -> InjectionProfile {
        self.adapters
            .get(id)
            .map(|adapter| adapter.injection_profile())
            .unwrap_or_else(InjectionProfile::unsupported)
    }

    /// 检测所有工具的安装状态（保持注册顺序）。
    ///
    /// 每个工具一个线程并行检测：耗时大头是逐个起 `--version` 子进程（每个最长 5s），
    /// 串行时总耗时是各工具之和，并行后约等于最慢的那一个。
    ///
    /// 并行有一个要补的口子：解析全部落空时的「重读机器环境」自愈（`fresh_environment_dirs`）
    /// 同一时刻只放一个线程去读，抢不到闸门的直接按 not found 返回。串行时后面的工具会
    /// 命中前面那次读出的快照，并行时它们却可能同时落空。所以第一轮之后，对报 not found
    /// 的工具再串行补测一次——此时快照已在限频窗口内，补测只是几次文件系统查找。
    pub fn detect_all(&self) -> Vec<CliToolInfo> {
        let adapters: Vec<&Arc<dyn CliToolAdapter>> = self
            .order
            .iter()
            .filter_map(|id| self.adapters.get(id))
            .collect();
        let first_pass: Vec<CliToolInfo> = std::thread::scope(|scope| {
            let handles: Vec<_> = adapters
                .iter()
                .map(|adapter| scope.spawn(move || adapter.detect()))
                .collect();
            handles
                .into_iter()
                .map(|handle| {
                    handle
                        .join()
                        .unwrap_or_else(|payload| std::panic::resume_unwind(payload))
                })
                .collect()
        });
        first_pass
            .into_iter()
            .zip(adapters)
            .map(|(info, adapter)| {
                if info.installed {
                    info
                } else {
                    adapter.detect()
                }
            })
            .collect()
    }

    /// 收集所有工具的全局命令目录（保持注册顺序，过滤 None）
    pub fn global_commands_dirs(&self) -> Vec<(String, PathBuf)> {
        self.order
            .iter()
            .filter_map(|id| {
                self.adapters
                    .get(id)
                    .and_then(|a| a.global_commands_dir().map(|dir| (id.clone(), dir)))
            })
            .collect()
    }

    /// 收集所有工具的全局技能目录（保持注册顺序，过滤 None）
    pub fn global_skills_dirs(&self) -> Vec<(String, PathBuf)> {
        self.order
            .iter()
            .filter_map(|id| {
                self.adapters
                    .get(id)
                    .and_then(|a| a.global_skills_dir().map(|dir| (id.clone(), dir)))
            })
            .collect()
    }

    /// 列出所有工具的能力声明（保持注册顺序，带 id）
    pub fn list_capabilities(&self) -> Vec<(String, CliToolCapabilities)> {
        self.order
            .iter()
            .filter_map(|id| {
                self.adapters
                    .get(id)
                    .map(|a| (id.clone(), a.capabilities().clone()))
            })
            .collect()
    }
}

impl Default for CliToolRegistry {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
#[path = "registry_tests.rs"]
mod tests;
