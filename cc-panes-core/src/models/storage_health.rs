//! 启动期存储降级记录。
//!
//! 主库（SQLite）或记忆库打不开时，app 会退回内存库以保证还能打开窗口；
//! 但内存库在退出时整体丢弃——当天所有改动都会消失。这里把每次降级记下来，
//! 交给前端做一条「确认前不消失」的告警，而不是只留一行日志。

use std::path::Path;
use std::sync::Mutex;

use serde::Serialize;

/// 退回内存库的存储组件。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum StorageComponent {
    /// 主数据库（项目、历史、待办等）。
    Database,
    /// 共享记忆库（MemoryService）。
    Memory,
}

/// 一次「持久化存储打不开、改用内存库」的记录。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StorageFallback {
    pub component: StorageComponent,
    /// 原本要打开的文件路径。
    pub path: String,
    /// 打开失败的错误文本。
    pub error: String,
}

/// 序列化给前端的快照。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StorageHealthSnapshot {
    /// 为 true 时至少一个组件在用内存库，退出后数据不会保存。
    pub degraded: bool,
    pub fallbacks: Vec<StorageFallback>,
}

/// 进程内的存储降级登记处（启动阶段写入，前端轮询读取）。
#[derive(Debug, Default)]
pub struct StorageHealth {
    fallbacks: Mutex<Vec<StorageFallback>>,
}

impl StorageHealth {
    pub fn new() -> Self {
        Self::default()
    }

    /// 记录一次内存库降级。
    pub fn record_fallback(
        &self,
        component: StorageComponent,
        path: &Path,
        error: impl std::fmt::Display,
    ) {
        let entry = StorageFallback {
            component,
            path: path.display().to_string(),
            error: error.to_string(),
        };
        let mut guard = self
            .fallbacks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.push(entry);
    }

    pub fn is_degraded(&self) -> bool {
        !self.snapshot().fallbacks.is_empty()
    }

    pub fn snapshot(&self) -> StorageHealthSnapshot {
        let fallbacks = self
            .fallbacks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        StorageHealthSnapshot {
            degraded: !fallbacks.is_empty(),
            fallbacks,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn healthy_by_default() {
        let health = StorageHealth::new();
        assert!(!health.is_degraded());
        assert_eq!(health.snapshot(), StorageHealthSnapshot::default());
    }

    #[test]
    fn records_each_fallback_with_path_and_error() {
        let health = StorageHealth::new();
        health.record_fallback(
            StorageComponent::Database,
            Path::new("/data/cc-panes.db"),
            "database is locked",
        );
        health.record_fallback(
            StorageComponent::Memory,
            Path::new("/data/memory.db"),
            "permission denied",
        );

        let snapshot = health.snapshot();
        assert!(snapshot.degraded);
        assert!(health.is_degraded());
        assert_eq!(snapshot.fallbacks.len(), 2);
        assert_eq!(snapshot.fallbacks[0].component, StorageComponent::Database);
        assert_eq!(snapshot.fallbacks[0].path, "/data/cc-panes.db");
        assert_eq!(snapshot.fallbacks[0].error, "database is locked");
        assert_eq!(snapshot.fallbacks[1].component, StorageComponent::Memory);
    }

    #[test]
    fn serializes_camel_case_for_frontend() {
        let health = StorageHealth::new();
        health.record_fallback(StorageComponent::Memory, Path::new("/m.db"), "boom");
        let json = serde_json::to_value(health.snapshot()).expect("serialize");
        assert_eq!(json["degraded"], true);
        assert_eq!(json["fallbacks"][0]["component"], "memory");
        assert_eq!(json["fallbacks"][0]["path"], "/m.db");
        assert_eq!(json["fallbacks"][0]["error"], "boom");
    }
}
