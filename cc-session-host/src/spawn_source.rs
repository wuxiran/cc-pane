//! 会话进程从哪来（[`SpawnSource`]）：宿主起本机 PTY，或接收调用方已经起好的 PTY-like 对象。

use cc_pty::{PtyConfig, PtySpawnResult};

/// 会话进程的来源，交给 [`super::SessionHost::spawn_process`]。
///
/// 来源与流控模式（[`super::FlowMode`]）是两个独立的选择，由调用方各自显式给出：
/// 宿主不从来源推断要不要 park——`Prespawned` 不一定是 SSH，是否共享传输只有调用方知道。
pub enum SpawnSource {
    /// 宿主经 [`cc_pty::spawn_pty`] 起本机 PTY。cwd 闸门（带错误码的校验）由调用方先做。
    Local(PtyConfig),
    /// 调用方已经起好的进程（例如 SSH channel，自己实现了 `PtyProcess` 与读写端），
    /// 宿主原样接管。
    Prespawned(PtySpawnResult),
}

#[cfg(test)]
#[path = "spawn_source_tests.rs"]
mod tests;
