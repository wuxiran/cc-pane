//! 后台写库任务的开关（docs/123「S2b 记录」，Codex S2 第二轮 #10）。
//!
//! 后台循环（用量统计的 flush / 扫描、会话索引扫描）每个周期写库之前问一次 gate。
//! 桌面从不设置 gate，恒为放行，行为不变；cc-panes-web 随附模式把它接到 data.db 的
//! 只读状态上：只读期间跳过本周期，状态恢复后下一个周期照常写。

use std::sync::{Arc, RwLock};

type GateFn = Arc<dyn Fn() -> bool + Send + Sync>;

/// 未设置时恒放行。
#[derive(Default)]
pub struct BackgroundWriteGate {
    gate: RwLock<Option<GateFn>>,
}

impl BackgroundWriteGate {
    /// 设置（或替换）判断函数：返回 `false` 时后台写入跳过本周期。
    pub fn set(&self, gate: impl Fn() -> bool + Send + Sync + 'static) {
        let mut slot = self.gate.write().unwrap_or_else(|p| p.into_inner());
        *slot = Some(Arc::new(gate));
    }

    /// 本周期能否写库。未设置 gate 时为 `true`。
    pub fn allows_writes(&self) -> bool {
        let gate = self.gate.read().unwrap_or_else(|p| p.into_inner()).clone();
        gate.is_none_or(|gate| gate())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};

    #[test]
    fn unset_gate_allows_and_set_gate_is_consulted_each_time() {
        let gate = BackgroundWriteGate::default();
        assert!(gate.allows_writes());
        let open = Arc::new(AtomicBool::new(false));
        let flag = open.clone();
        gate.set(move || flag.load(Ordering::SeqCst));
        assert!(!gate.allows_writes());
        open.store(true, Ordering::SeqCst);
        assert!(gate.allows_writes());
    }
}
