//! 业务挂点（observer / 退出钩子）的 panic 隔离（P11）。
//!
//! 宿主线程（读线程、等待线程）不能被某个业务实现的 panic 带走：读线程死了输出就停，
//! 等待线程死了 terminal-exit 就永远不发。所以每次调用业务代码都包一层 `catch_unwind`，
//! panic 的那个实现随后被禁用（丢弃，不复用它可能已半更新的状态），其余照常。

use std::any::Any;
use std::panic::{catch_unwind, AssertUnwindSafe};

/// 跑一次业务回调；panic 时返回 panic 消息（payload 已安全丢弃）。
/// 有返回值的业务方法（例如 `name()`）也走这里，同样不能把 panic 漏到宿主线程。
///
/// `AssertUnwindSafe`：panic 之后不再碰这个实现的 `&mut self`（调用方会禁用它），
/// 它共享出去的状态（`Arc<Mutex<..>>` 等）由各使用方按中毒恢复处理，宿主不读。
pub(super) fn guarded<R>(run: impl FnOnce() -> R) -> Result<R, String> {
    match catch_unwind(AssertUnwindSafe(run)) {
        Ok(value) => Ok(value),
        Err(payload) => {
            let message = panic_message(payload.as_ref());
            discard(payload);
            Err(message)
        }
    }
}

/// 丢弃一个值，但不让它的析构 panic 传出来（panic payload、被禁用的实现都走这里）。
pub(super) fn discard<T>(value: T) {
    if let Err(second) = catch_unwind(AssertUnwindSafe(move || drop(value))) {
        // 第二个 payload 的析构也可能 panic：泄漏它，不再冒险。
        std::mem::forget(second);
    }
}

/// `name()` 本身 panic 时日志里用的兜底名字。
pub(super) const UNKNOWN_NAME: &str = "<unknown>";

fn panic_message(payload: &(dyn Any + Send)) -> String {
    payload
        .downcast_ref::<&str>()
        .map(|message| (*message).to_string())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "<non-string panic payload>".to_string())
}
