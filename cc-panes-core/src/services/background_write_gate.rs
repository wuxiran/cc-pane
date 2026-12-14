//! 后台写库的许可（docs/123「S2b 记录」，Codex S2 第二轮 #10、S2b 第二轮 HIGH）。
//!
//! 用量统计的 flush / 扫描、会话索引扫描**每次写库之前**取一个许可，写完就放：
//! - 桌面从不设置 gate，许可恒给、是空的，行为不变；
//! - cc-panes-web 随附模式把它接到 data.db 的写入门控上：许可持有期间宿主不会把连接
//!   切成只读；只读、「待只读」或正在切换时不给，调用方跳过这次写（扫描就此停下）。
//!
//! 许可只包住写库那一步，不包住读日志、解析等耗时工作：扫描再长也不挡只读切换。

use std::sync::{Arc, RwLock};

/// 一次写库的许可。持有期间宿主保证库可写；drop 即释放。
pub struct BackgroundWritePermit {
    _held: Option<Box<dyn Send>>,
}

impl BackgroundWritePermit {
    /// 宿主发的许可：`held` 在许可 drop 时一起 drop。
    pub fn holding(held: impl Send + 'static) -> Self {
        Self {
            _held: Some(Box::new(held)),
        }
    }

    /// 不受限（未设置 gate）时的空许可。
    pub fn unrestricted() -> Self {
        Self { _held: None }
    }
}

type GateFn = Arc<dyn Fn() -> Option<BackgroundWritePermit> + Send + Sync>;

/// 未设置时恒给空许可。
#[derive(Default)]
pub struct BackgroundWriteGate {
    gate: RwLock<Option<GateFn>>,
}

impl BackgroundWriteGate {
    /// 设置（或替换）发许可的函数：返回 `None` 时这次写库跳过。必须不阻塞。
    pub fn set(&self, gate: impl Fn() -> Option<BackgroundWritePermit> + Send + Sync + 'static) {
        let mut slot = self.gate.write().unwrap_or_else(|p| p.into_inner());
        *slot = Some(Arc::new(gate));
    }

    /// 取一次写库的许可；`None` 表示现在不能写。未设置 gate 时恒为空许可。
    pub fn try_write(&self) -> Option<BackgroundWritePermit> {
        let gate = self.gate.read().unwrap_or_else(|p| p.into_inner()).clone();
        match gate {
            None => Some(BackgroundWritePermit::unrestricted()),
            Some(gate) => gate(),
        }
    }

    /// 周期开始前的粗判（取一次许可立即放掉）：不能写时整轮跳过，省掉无用的读日志。
    /// 真正写库前仍要 [`BackgroundWriteGate::try_write`]。
    pub fn allows_writes(&self) -> bool {
        self.try_write().is_some()
    }
}

/// 写库被跳过时扫描返回的错误文本：扫描循环据此停下，而不是对每个文件各报一次失败。
pub const BACKGROUND_WRITES_PAUSED: &str = "database writes are paused";

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    #[test]
    fn unset_gate_allows_and_set_gate_is_consulted_each_time() {
        let gate = BackgroundWriteGate::default();
        assert!(gate.allows_writes());
        assert!(gate.try_write().is_some());
        let open = Arc::new(AtomicBool::new(false));
        let flag = open.clone();
        gate.set(move || {
            flag.load(Ordering::SeqCst)
                .then(BackgroundWritePermit::unrestricted)
        });
        assert!(!gate.allows_writes());
        open.store(true, Ordering::SeqCst);
        assert!(gate.allows_writes());
    }

    #[test]
    fn permit_holds_the_host_token_until_dropped() {
        struct Token(Arc<AtomicUsize>);
        impl Drop for Token {
            fn drop(&mut self) {
                self.0.fetch_sub(1, Ordering::SeqCst);
            }
        }
        let live = Arc::new(AtomicUsize::new(0));
        let gate = BackgroundWriteGate::default();
        let counter = live.clone();
        gate.set(move || {
            counter.fetch_add(1, Ordering::SeqCst);
            Some(BackgroundWritePermit::holding(Token(counter.clone())))
        });
        let permit = gate.try_write().expect("permit");
        assert_eq!(live.load(Ordering::SeqCst), 1);
        drop(permit);
        assert_eq!(live.load(Ordering::SeqCst), 0);
    }
}
