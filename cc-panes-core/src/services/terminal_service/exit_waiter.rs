//! 等待线程：进程退出后等输出排空，再跑退出钩子（归档、告警、清理）并发退出事件。

use super::exit_hook::{ExitCtx, ExitHook};
use super::*;
use std::thread;

pub(super) struct ExitWaiter {
    pub(super) session_id: String,
    pub(super) process: Arc<dyn PtyProcess>,
    pub(super) pid: u32,
    pub(super) reader_thread: thread::JoinHandle<()>,
    pub(super) batch_thread: thread::JoinHandle<()>,
    pub(super) emitter: Arc<dyn EventEmitter>,
    pub(super) exit_code: ExitCodeSlot,
    pub(super) paste_ready: Arc<AtomicBool>,
    pub(super) output_flow: Arc<OutputFlowGate>,
    /// 业务收尾，按 `Vec` 顺序在各阶段执行（见 `exit_hook.rs`）。
    pub(super) hooks: Vec<Box<dyn ExitHook>>,
}

impl ExitWaiter {
    pub(super) fn spawn(self) -> Result<std::thread::JoinHandle<()>> {
        crate::pty::thread::spawn_named("cc-panes-pty-wait", move || self.run())
            .map_err(|error| launch_threads::spawn_error("process waiter", error))
    }

    fn run(self) {
        let Self {
            session_id: sid,
            process: process_for_wait,
            pid: wait_pid,
            reader_thread,
            batch_thread,
            emitter: wait_emitter,
            exit_code: wait_exit_code,
            paste_ready: wait_paste_ready,
            output_flow: wait_output_flow,
            mut hooks,
        } = self;
        let waited_exit_code = match process_for_wait.wait() {
            Ok(status) => Some(status.code().unwrap_or(-1)),
            Err(error) => {
                warn!(%error, session_id = %sid, "PTY wait failed; no exit proof available");
                None
            }
        };
        let process_exit_code = waited_exit_code.unwrap_or(-1);
        // Closing the ConPTY master signals EOF while the reader is still draining.
        // The final exit event follows every queued output event.
        wait_output_flow.release();
        process_for_wait.close_output();
        if reader_thread.join().is_err() {
            warn!(session_id = %sid, "PTY reader failed before output drained");
        }
        if batch_thread.join().is_err() {
            warn!(session_id = %sid, "PTY output batcher failed before exit");
        }
        if let Ok(mut stored_exit_code) = wait_exit_code.lock() {
            *stored_exit_code = waited_exit_code;
        }
        info!(session_id = %sid, exit_code = process_exit_code, "PTY process exited");

        let ctx = ExitCtx {
            session_id: &sid,
            pid: wait_pid,
            waited_exit_code,
            exit_code: process_exit_code,
        };
        for hook in hooks.iter_mut() {
            hook.on_drained(&ctx);
        }

        // 标记为已退出
        wait_paste_ready.store(false, Ordering::Release);
        // 拆除释放（B-1）：进程自己结束时 reader 可能正 park 着——它在等 ACK，
        // 而没人会再来 ACK，于是要空等一整个失效窗口才发现 PTY 已关。放行让它
        // 立刻走到 read() 拿到 EOF 并退出循环。
        wait_output_flow.release();

        // 冷回放抑制、归档等必须先于 terminal-exit 完成（daemon 收到 exit 就同步落盘
        // .output），所以 on_drained / before_exit_event 两个阶段都排在 exit 事件前面。
        for hook in hooks.iter_mut() {
            hook.before_exit_event(&ctx);
        }

        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = wait_emitter.emit(
                EV::TERMINAL_EXIT,
                serde_json::to_value(&TerminalExit {
                    session_id: sid.clone(),
                    exit_code: process_exit_code,
                })
                .unwrap_or_default(),
            );
        }));

        for hook in hooks.iter_mut() {
            hook.after_exit_event(&ctx);
        }
    }
}
