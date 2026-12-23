//! 直接跑真实的 `OutputBatcher` 线程（不再用旁路模拟 / 扫源码字符串）。
//!
//! 合批窗口的时钟被冻结（`spawn_with_clock`），`batch_clock.due()` 恒为 false，
//! 于是三条刷出路径各自只能由一种条件触发：
//!
//! - **阈值**：通道里预先灌满 ≥16KB，`try_recv` 排空循环越线即刷；
//! - **recv 超时**：发送端保持存活、通道排空后，`recv_timeout` 真实等满 16ms；
//! - **断开**：spawn 前就丢掉发送端，排空后 `recv_timeout` 立即返回 Disconnected。
//!
//! 需要同批的 chunk 都在 spawn 之前写入通道；测试只靠「等投递通知」与 `join` 同步，没有
//! 固定时长的 sleep；等待上限 10s 只是防挂死的兜底。

use super::OutputBatcher;
use crate::models::TerminalGeometry;
use crate::output_flow::OutputFlowGate;
use crate::output_sink::OutputSink;
use std::collections::VecDeque;
use std::sync::{mpsc, Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

const SID: &str = "s-batch";
const THRESHOLD: usize = 16384;
const WAIT: Duration = Duration::from_secs(10);

#[derive(Clone, Copy, Debug)]
enum Reply {
    Delivered,
    Failed,
    Panics,
}

#[derive(Clone, Debug, PartialEq)]
struct Delivery {
    session_id: String,
    data: String,
    end_seq: Option<u64>,
    geometry: Option<(u16, u16)>,
    /// 进入 `deliver` 时闸门的 sent_seq——看得到上一批是否被记了账。
    sent_seq_at_call: u64,
}

/// 按脚本应答的 sink；脚本用完后一律回 `Delivered`。
struct ScriptedSink {
    gate: Arc<OutputFlowGate>,
    replies: Mutex<VecDeque<Reply>>,
    calls: Mutex<Vec<Delivery>>,
    notify: Mutex<mpsc::Sender<()>>,
}

impl OutputSink for ScriptedSink {
    fn deliver(
        &self,
        session_id: &str,
        batch: &str,
        end_seq: Option<u64>,
        geometry: Option<TerminalGeometry>,
    ) -> bool {
        self.calls.lock().unwrap().push(Delivery {
            session_id: session_id.to_string(),
            data: batch.to_string(),
            end_seq,
            geometry: geometry.map(|g| (g.cols, g.rows)),
            sent_seq_at_call: self.gate.sent_seq(),
        });
        let _ = self.notify.lock().unwrap().send(());
        let reply = self
            .replies
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or(Reply::Delivered);
        match reply {
            Reply::Delivered => true,
            Reply::Failed => false,
            Reply::Panics => panic!("scripted sink panic"),
        }
    }

    fn desync(&self, _session_id: &str) {}

    fn exited(&self, _session_id: &str, _exit_code: Option<i32>) {}
}

struct Harness {
    sink: Arc<ScriptedSink>,
    gate: Arc<OutputFlowGate>,
    sender: Option<mpsc::Sender<(String, Option<u64>)>>,
    delivered: mpsc::Receiver<()>,
    handle: JoinHandle<()>,
}

impl Harness {
    /// 先把 `chunks` 全部写进通道再 spawn；`keep_open=false` 则 spawn 前丢掉发送端。
    fn start(chunks: Vec<(String, Option<u64>)>, replies: Vec<Reply>, keep_open: bool) -> Self {
        Self::start_with_gate(OutputFlowGate::new(), chunks, replies, keep_open)
    }

    fn start_with_gate(
        gate: OutputFlowGate,
        chunks: Vec<(String, Option<u64>)>,
        replies: Vec<Reply>,
        keep_open: bool,
    ) -> Self {
        let gate = Arc::new(gate);
        let (notify, delivered) = mpsc::channel();
        let sink = Arc::new(ScriptedSink {
            gate: Arc::clone(&gate),
            replies: Mutex::new(replies.into()),
            calls: Mutex::new(Vec::new()),
            notify: Mutex::new(notify),
        });
        let (tx, rx) = mpsc::channel();
        for chunk in chunks {
            tx.send(chunk).unwrap();
        }
        let sender = keep_open.then_some(tx);
        let frozen = Instant::now();
        let handle = OutputBatcher {
            session_id: SID.to_string(),
            sink: sink.clone() as Arc<dyn OutputSink>,
            output_flow: Arc::clone(&gate),
            receiver: rx,
        }
        .spawn_with_clock(move || frozen)
        .expect("spawn batcher");
        Self {
            sink,
            gate,
            sender,
            delivered,
            handle,
        }
    }

    fn wait_deliveries(&self, n: usize) {
        for _ in 0..n {
            self.delivered
                .recv_timeout(WAIT)
                .expect("batcher did not deliver in time");
        }
    }

    fn send(&self, data: &str, end_seq: Option<u64>) {
        self.sender
            .as_ref()
            .expect("sender kept open")
            .send((data.to_string(), end_seq))
            .unwrap();
    }

    /// 关闭发送端并等合批线程退出，之后 `calls` / `gate` 都不再变化。
    fn finish(mut self) -> (Vec<Delivery>, Arc<OutputFlowGate>) {
        self.sender.take();
        self.handle.join().expect("batcher thread must not panic");
        let calls = self.sink.calls.lock().unwrap().clone();
        (calls, self.gate)
    }

    fn calls(&self) -> Vec<Delivery> {
        self.sink.calls.lock().unwrap().clone()
    }
}

fn chunk(data: &str, end_seq: Option<u64>) -> (String, Option<u64>) {
    (data.to_string(), end_seq)
}

fn delivery(data: &str, end_seq: Option<u64>, sent_seq_at_call: u64) -> Delivery {
    Delivery {
        session_id: SID.to_string(),
        data: data.to_string(),
        end_seq,
        geometry: None,
        sent_seq_at_call,
    }
}

/// 阈值越线的那一批：`head` + 16KB，end seq 是让它越线的 chunk。
fn threshold_chunks() -> (String, Vec<(String, Option<u64>)>) {
    let big = "x".repeat(THRESHOLD);
    let first = format!("head{big}");
    (first, vec![chunk("head", Some(10)), (big, Some(11))])
}

// --- 三条刷出路径 ---

/// 阈值路径：越线即刷，不等 16ms 窗口；批的 end seq 是越线的那个 chunk，
/// 越线之后的 chunk 进下一批。
#[test]
fn size_threshold_flush_delivers_exact_bytes_and_last_chunk_seq() {
    let (first, mut chunks) = threshold_chunks();
    chunks.push(chunk("tail", Some(12)));
    chunks.push(chunk("more", Some(13)));
    let h = Harness::start(chunks, vec![], true);

    // 第二批：残留在通道里的两个 chunk 合成一批（发送端存活 → 走 recv 超时刷出）。
    h.wait_deliveries(2);
    let (calls, gate) = h.finish();
    assert_eq!(
        calls,
        vec![
            delivery(&first, Some(11), 0),
            delivery("tailmore", Some(13), 11),
        ]
    );
    assert_eq!(gate.sent_seq(), 13);
}

/// recv 超时路径：低吞吐时数据不滞留；每批取本批最后一个 chunk 的 seq，
/// 不带上一批的 seq。
#[test]
fn timeout_flush_delivers_exact_bytes_and_last_chunk_seq() {
    let h = Harness::start(vec![chunk("a", Some(1)), chunk("b", Some(2))], vec![], true);

    h.wait_deliveries(1);
    assert!(
        !h.handle.is_finished(),
        "发送端仍存活，这一批只能来自 recv 超时，而不是断开路径"
    );
    assert_eq!(h.calls(), vec![delivery("ab", Some(2), 0)]);

    h.send("c", Some(3));
    h.wait_deliveries(1);
    // 不带 seq 的批整批为 None，不得沿用上一批的 seq。
    h.send("d", None);
    h.wait_deliveries(1);

    let (calls, gate) = h.finish();
    assert_eq!(
        calls,
        vec![
            delivery("ab", Some(2), 0),
            delivery("c", Some(3), 2),
            delivery("d", None, 3),
        ],
        "断开时批为空，不应再多投一次"
    );
    assert_eq!(gate.sent_seq(), 3, "None seq 的批不计 in-flight");
}

/// 断开路径：读取线程退出时刷出残留数据，然后合批线程退出。
/// 同批末位 chunk 为 None（旧 daemon 不发 seq）时整批为 None，不得回退到前一个
/// chunk 的 seq——那会让 anchor 指向本批没覆盖到的位置。
#[test]
fn disconnect_flush_delivers_exact_bytes_and_last_chunk_seq() {
    let h = Harness::start(
        vec![chunk("a", Some(1)), chunk("b", Some(2))],
        vec![],
        false,
    );
    let (calls, gate) = h.finish();
    assert_eq!(calls, vec![delivery("ab", Some(2), 0)]);
    assert_eq!(gate.sent_seq(), 2);

    let h = Harness::start(vec![chunk("a", Some(1)), chunk("b", None)], vec![], false);
    let (calls, gate) = h.finish();
    assert_eq!(calls, vec![delivery("ab", None, 0)]);
    assert_eq!(gate.sent_seq(), 0);
}

// --- 投递记账（B-5）---

/// 成功投递后 sent_seq 前进到该批的 end seq；geometry 随第一批下发且只发一次。
#[test]
fn successful_delivery_advances_sent_seq_to_batch_end_seq() {
    let gate = OutputFlowGate::new();
    gate.note_geometry(120, 40);
    let (first, mut chunks) = threshold_chunks();
    chunks.push(chunk("tail", Some(12)));
    let h = Harness::start_with_gate(gate, chunks, vec![], false);

    let (calls, gate) = h.finish();
    let mut expected_first = delivery(&first, Some(11), 0);
    expected_first.geometry = Some((120, 40));
    assert_eq!(
        calls,
        vec![expected_first, delivery("tail", Some(12), 11)],
        "第二批进入 deliver 时第一批必须已记账"
    );
    assert_eq!(gate.sent_seq(), 12);
}

fn assert_unsent_batch_is_not_counted(reply: Reply) {
    let (first, mut chunks) = threshold_chunks();
    chunks.push(chunk("tail", Some(12)));
    let h = Harness::start(chunks, vec![reply], false);

    let (calls, gate) = h.finish();
    assert_eq!(
        calls,
        vec![
            delivery(&first, Some(11), 0),
            // 第一批没送达：第二批进 deliver 时 sent_seq 仍是 0。
            delivery("tail", Some(12), 0),
        ],
        "{reply:?}: 未送达的批不得记账，且合批线程必须继续工作"
    );
    assert_eq!(gate.sent_seq(), 12, "{reply:?}: 之后的成功投递照常记账");

    // 最后一批（断开路径）也未送达：sent_seq 一步都不前进。
    let h = Harness::start(vec![chunk("a", Some(1))], vec![reply], false);
    let (calls, gate) = h.finish();
    assert_eq!(calls, vec![delivery("a", Some(1), 0)]);
    assert_eq!(gate.sent_seq(), 0, "{reply:?}: 未送达的批不得记账");
    assert_eq!(gate.in_flight(), 0);
}

#[test]
fn failed_delivery_does_not_advance_sent_seq() {
    assert_unsent_batch_is_not_counted(Reply::Failed);
}

#[test]
fn panicking_delivery_does_not_advance_sent_seq() {
    assert_unsent_batch_is_not_counted(Reply::Panics);
}

/// recv 超时路径上的失败同样不记账（三处刷出各自调用 `note_emitted`）。
#[test]
fn failed_timeout_flush_does_not_advance_sent_seq() {
    let h = Harness::start(
        vec![chunk("a", Some(1))],
        vec![Reply::Failed, Reply::Panics],
        true,
    );
    h.wait_deliveries(1);
    h.send("b", Some(2));
    h.wait_deliveries(1);
    h.send("c", Some(3));
    h.wait_deliveries(1);
    let (calls, gate) = h.finish();
    assert_eq!(
        calls,
        vec![
            delivery("a", Some(1), 0),
            delivery("b", Some(2), 0),
            delivery("c", Some(3), 0),
        ]
    );
    assert_eq!(gate.sent_seq(), 3);
}
