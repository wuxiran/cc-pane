//! 输出合批线程：把读取线程送来的片段攒成批再发给前端，降低 IPC 事件频率。

use super::*;

pub(super) struct OutputBatcher {
    pub(super) session_id: String,
    pub(super) emitter: Arc<dyn EventEmitter>,
    pub(super) output_flow: Arc<OutputFlowGate>,
    pub(super) receiver: mpsc::Receiver<(String, Option<u64>)>,
}

impl OutputBatcher {
    pub(super) fn spawn(self) -> Result<std::thread::JoinHandle<()>> {
        crate::pty::thread::spawn_named("cc-panes-pty-batch", move || self.run())
            .map_err(|error| launch_threads::spawn_error("output batcher", error))
    }

    fn run(self) {
        let Self {
            session_id: batch_sid,
            emitter: batch_emitter,
            output_flow: batch_flow,
            receiver: batch_rx,
        } = self;
        const BATCH_SIZE_THRESHOLD: usize = 16384; // 16KB

        // 只有**真正发出去**的批才计 in-flight（B-5）。emit 返回 Err 时字节根本
        // 没到前端（例如 Windows webview 恢复期 emits 被挂起），照样记账就是
        // 凭空造出一笔永远等不到 ACK 的债，Stage 3 的闸门会据此把生产者永久暂停。
        let note_emitted = |flow: &OutputFlowGate, emitted: bool, end_seq: Option<u64>| {
            if emitted {
                flow.note_sent(end_seq);
            }
        };

        let mut batch = String::with_capacity(BATCH_SIZE_THRESHOLD);
        let mut batch_end_seq: Option<u64> = None;
        let mut batch_clock = output_batch_clock::OutputBatchClock::default();
        loop {
            match batch_rx.recv_timeout(batch_clock.wait(Instant::now())) {
                Ok((data, end_seq)) => {
                    batch_clock.note_data(Instant::now());
                    batch.push_str(&data);
                    batch_end_seq = end_seq;
                    // 排空通道中已有的数据
                    while let Ok((more, more_seq)) = batch_rx.try_recv() {
                        batch.push_str(&more);
                        batch_end_seq = more_seq;
                        if batch.len() >= BATCH_SIZE_THRESHOLD {
                            break;
                        }
                    }
                    // 达到大小阈值则立即刷出；击键回显也走这条快路，不必等满
                    // 16ms 窗口——回显延迟是用户直接可感知的（Orca
                    // src/main/ipc/pty.ts:2681-2682 同款判据）。
                    if batch.len() >= BATCH_SIZE_THRESHOLD
                        || batch_flow.is_interactive_echo(batch.len())
                        || batch_clock.due(Instant::now())
                    {
                        let end_seq = batch_end_seq.take();
                        let emitted =
                            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                                batch_emitter
                                    .emit(
                                        EV::TERMINAL_OUTPUT,
                                        serde_json::to_value(&TerminalOutput {
                                            session_id: batch_sid.clone(),
                                            data: std::mem::take(&mut batch),
                                            end_seq,
                                            geometry: batch_flow.take_geometry(),
                                        })
                                        .unwrap_or_default(),
                                    )
                                    .is_ok()
                            }))
                            .unwrap_or(false);
                        note_emitted(&batch_flow, emitted, end_seq);
                        batch = String::with_capacity(BATCH_SIZE_THRESHOLD);
                        batch_clock.clear();
                    }
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                    // 超时：刷出累积的数据（保证低吞吐场景下数据不滞留）
                    if !batch.is_empty() {
                        let end_seq = batch_end_seq.take();
                        let emitted =
                            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                                batch_emitter
                                    .emit(
                                        EV::TERMINAL_OUTPUT,
                                        serde_json::to_value(&TerminalOutput {
                                            session_id: batch_sid.clone(),
                                            data: std::mem::take(&mut batch),
                                            end_seq,
                                            geometry: batch_flow.take_geometry(),
                                        })
                                        .unwrap_or_default(),
                                    )
                                    .is_ok()
                            }))
                            .unwrap_or(false);
                        note_emitted(&batch_flow, emitted, end_seq);
                        batch = String::with_capacity(BATCH_SIZE_THRESHOLD);
                    }
                    batch_clock.clear();
                }
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                    // 读取线程退出，刷出残留数据
                    if !batch.is_empty() {
                        let end_seq = batch_end_seq.take();
                        let emitted =
                            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                                batch_emitter
                                    .emit(
                                        EV::TERMINAL_OUTPUT,
                                        serde_json::to_value(&TerminalOutput {
                                            session_id: batch_sid.clone(),
                                            data: batch,
                                            end_seq,
                                            geometry: batch_flow.take_geometry(),
                                        })
                                        .unwrap_or_default(),
                                    )
                                    .is_ok()
                            }))
                            .unwrap_or(false);
                        note_emitted(&batch_flow, emitted, end_seq);
                    }
                    break;
                }
            }
        }
    }
}
