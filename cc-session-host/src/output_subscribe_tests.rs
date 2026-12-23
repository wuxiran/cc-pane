use super::{
    register, subscription_start, OutputSubscribers, SubscriptionEvent, SubscriptionStart,
};
use crate::models::TerminalGeometry;
use crate::output_reader::push_replay;
use crate::replay::ReplayBuffer;
use crate::{FlowMode, HostIo, OutputSink, SessionHost, SpawnSpec};
use anyhow::Result;
use cc_pty::PtyProcess;
use std::io::Read;
use std::process::ExitStatus;
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

fn replay_with(chunks: &[&str], max_bytes: usize) -> ReplayBuffer {
    let mut replay = ReplayBuffer::new(max_bytes);
    for chunk in chunks {
        replay.push(chunk);
    }
    replay
}

fn delta(start: SubscriptionStart) -> (String, u64) {
    match start {
        SubscriptionStart::Delta { data, end_seq } => (data, end_seq),
        SubscriptionStart::NeedsSnapshot { .. } => panic!("expected a delta"),
    }
}

fn snapshot_end_seq(start: SubscriptionStart) -> u64 {
    match start {
        SubscriptionStart::NeedsSnapshot { snapshot } => snapshot.end_seq,
        SubscriptionStart::Delta { .. } => panic!("expected needs-snapshot"),
    }
}

#[test]
fn start_is_the_delta_from_a_chunk_boundary() {
    let replay = replay_with(&["ab", "cd", "ef"], 1 << 20);
    assert_eq!(delta(subscription_start(&replay, 0)), ("abcdef".into(), 6));
    assert_eq!(delta(subscription_start(&replay, 2)), ("cdef".into(), 6));
    // 已经追平：空增量，实时流从 6 接着来。
    assert_eq!(delta(subscription_start(&replay, 6)), (String::new(), 6));
}

#[test]
fn start_needs_snapshot_when_from_seq_cannot_be_continued() {
    // 上限 4 字节：第一个 chunk 被淘汰，窗口从 2 开始。
    let replay = replay_with(&["ab", "cd", "ef"], 4);
    assert_eq!(replay.window_start_seq, 2);
    // 早于窗口。
    assert_eq!(snapshot_end_seq(subscription_start(&replay, 1)), 6);
    assert_eq!(snapshot_end_seq(subscription_start(&replay, 0)), 6);
    // 落在 chunk 中间：不切开（可能掐断 VT 序列）。
    assert_eq!(snapshot_end_seq(subscription_start(&replay, 3)), 6);
    // 晚于已推入量（别的世代的 seq）。
    assert_eq!(snapshot_end_seq(subscription_start(&replay, 7)), 6);
    // 窗口起点本身可以续。
    assert_eq!(delta(subscription_start(&replay, 2)), ("cdef".into(), 6));
}

fn chunk(data: &str, end_seq: u64) -> SubscriptionEvent {
    SubscriptionEvent::Chunk {
        data: data.into(),
        end_seq,
    }
}

#[test]
fn overflow_drops_whole_chunks_then_marks_desync() {
    let mut subscribers = OutputSubscribers::default();
    let events = subscribers.add(2);
    subscribers.publish("a", 1);
    subscribers.publish("b", 2);
    // 队列满：整段丢弃并闩住 desync。
    subscribers.publish("c", 3);
    assert_eq!(events.try_recv().unwrap(), chunk("a", 1));
    // 闩住期间即使队列有空位也不恢复投递：d 同样跳过，Desync 之前只有丢失点之前的 chunk。
    subscribers.publish("d", 4);
    assert_eq!(events.try_recv().unwrap(), chunk("b", 2));
    assert_eq!(events.try_recv().unwrap(), SubscriptionEvent::Desync);
    assert_eq!(events.try_recv(), Err(mpsc::TryRecvError::Empty));
    // 消费方取走 Desync 后恢复投递；end_seq 照旧落 chunk 边界。
    subscribers.publish("e", 5);
    assert_eq!(events.try_recv().unwrap(), chunk("e", 5));
    subscribers.publish("f", 6);
    assert_eq!(events.try_recv().unwrap(), chunk("f", 6));
}

/// M1：丢的是最后一段输出、之后再无 publish——排空队列后照样看到 Desync。
#[test]
fn overflow_on_the_last_chunk_is_observable_without_more_output() {
    let mut subscribers = OutputSubscribers::default();
    let events = subscribers.add(2);
    subscribers.publish("a", 1);
    subscribers.publish("b", 2);
    subscribers.publish("c", 3); // 丢弃，此后终端不再输出
    assert_eq!(events.try_recv().unwrap(), chunk("a", 1));
    assert_eq!(events.try_recv().unwrap(), chunk("b", 2));
    assert_eq!(events.try_recv().unwrap(), SubscriptionEvent::Desync);
    assert_eq!(events.try_recv(), Err(mpsc::TryRecvError::Empty));

    // 阻塞式接收同样不会空等：排空后立刻拿到 Desync。
    let blocking = subscribers.add(1);
    subscribers.publish("x", 4);
    subscribers.publish("y", 5); // 丢弃
    assert_eq!(
        blocking.recv_timeout(Duration::from_secs(10)),
        Ok(chunk("x", 4))
    );
    assert_eq!(
        blocking.recv_timeout(Duration::from_secs(10)),
        Ok(SubscriptionEvent::Desync)
    );
    assert_eq!(
        blocking.recv_timeout(Duration::from_millis(20)),
        Err(mpsc::RecvTimeoutError::Timeout)
    );
}

/// M1：溢出后读线程随即退出（close 丢掉发送端）——先报 Desync，再报断开。
#[test]
fn overflow_followed_by_reader_exit_reports_desync_before_disconnect() {
    let mut subscribers = OutputSubscribers::default();
    let polled = subscribers.add(1);
    let blocking = subscribers.add(1);
    let iterated = subscribers.add(1);
    subscribers.publish("a", 1);
    subscribers.publish("b", 2); // 三个都丢弃
    subscribers.close();

    assert_eq!(polled.try_recv().unwrap(), chunk("a", 1));
    assert_eq!(polled.try_recv().unwrap(), SubscriptionEvent::Desync);
    assert_eq!(polled.try_recv(), Err(mpsc::TryRecvError::Disconnected));

    assert_eq!(blocking.recv(), Ok(chunk("a", 1)));
    assert_eq!(blocking.recv(), Ok(SubscriptionEvent::Desync));
    assert_eq!(blocking.recv(), Err(mpsc::RecvError));

    assert_eq!(
        iterated.iter().collect::<Vec<_>>(),
        vec![chunk("a", 1), SubscriptionEvent::Desync]
    );
}

/// replay 锁失败时没有「队列满」在先：阻塞在空队列上的消费方也要被叫醒，且只报一次。
#[test]
fn mark_desynced_wakes_an_idle_consumer_once() {
    let mut subscribers = OutputSubscribers::default();
    let events = subscribers.add(4);
    subscribers.mark_desynced();
    subscribers.publish("lost", 1); // 闩住期间跳过
    assert_eq!(
        events.recv_timeout(Duration::from_secs(10)),
        Ok(SubscriptionEvent::Desync)
    );
    assert_eq!(events.try_recv(), Err(mpsc::TryRecvError::Empty));
    subscribers.publish("next", 2);
    assert_eq!(events.try_recv().unwrap(), chunk("next", 2));
}

#[test]
fn slow_subscriber_does_not_affect_others() {
    let mut subscribers = OutputSubscribers::default();
    let slow = subscribers.add(1);
    let fast = subscribers.add(8);
    for (index, data) in ["a", "b", "c"].iter().enumerate() {
        subscribers.publish(data, index as u64 + 1);
    }
    assert_eq!(
        fast.try_iter().collect::<Vec<_>>(),
        vec![chunk("a", 1), chunk("b", 2), chunk("c", 3)]
    );
    // 慢的那个丢了 b、c：排空后报 Desync，不拖累快的。
    assert_eq!(
        slow.try_iter().collect::<Vec<_>>(),
        vec![chunk("a", 1), SubscriptionEvent::Desync]
    );
}

#[test]
fn dropped_receivers_are_pruned_and_close_disconnects() {
    let mut subscribers = OutputSubscribers::default();
    drop(subscribers.add(4));
    let kept = subscribers.add(4);
    subscribers.publish("a", 1);
    assert_eq!(subscribers.len(), 1);
    subscribers.close();
    assert_eq!(kept.recv().unwrap(), chunk("a", 1));
    assert!(
        kept.recv().is_err(),
        "close must disconnect live subscribers"
    );
    let late = subscribers.add(4);
    assert!(
        late.recv().is_err(),
        "subscribing after close is disconnected"
    );
}

/// L2：接收端 drop 即注销，不必等下一次 publish / 读线程退出。
#[test]
fn dropping_the_receiver_unregisters_without_a_publish() {
    let subscribers = Arc::new(Mutex::new(OutputSubscribers::default()));
    let first = register(&subscribers, 4);
    let second = register(&subscribers, 4);
    assert_eq!(subscribers.lock().unwrap().len(), 2);
    drop(first);
    assert_eq!(subscribers.lock().unwrap().len(), 1);
    // 留下的那个照常收。
    subscribers.lock().unwrap().publish("a", 1);
    assert_eq!(second.try_recv().unwrap(), chunk("a", 1));
    drop(second);
    assert_eq!(subscribers.lock().unwrap().len(), 0);

    // 表已关闭时没登记，drop 也不会出错。
    subscribers.lock().unwrap().close();
    drop(register(&subscribers, 4));
    assert_eq!(subscribers.lock().unwrap().len(), 0);
}

/// L2：登记新订阅时清理接收端已不在的条目（即使它没走注销句柄）。
#[test]
fn adding_a_subscriber_prunes_receivers_that_are_gone() {
    let mut subscribers = OutputSubscribers::default();
    for _ in 0..10 {
        drop(subscribers.add(4));
    }
    let kept = subscribers.add(4);
    assert_eq!(subscribers.len(), 1);
    subscribers.publish("a", 1);
    assert_eq!(kept.try_recv().unwrap(), chunk("a", 1));
}

/// L2：空闲会话（没有输出、没有 publish）上反复订阅 / 退订，订阅表不增长。
#[test]
fn repeated_subscribe_and_drop_on_an_idle_session_stays_bounded() {
    let host = SessionHost::new();
    let io = HostIo::new("idle", 80, 24, 1 << 20, FlowMode::Disabled);
    let subscribers = io.subscribers.clone();
    let (writer_tx, _writer_rx) = mpsc::sync_channel(1);
    host.lock_sessions_recover().insert(
        "idle".into(),
        io.into_host_session(Arc::new(ExitedProcess), writer_tx),
    );
    let kept = host.subscribe("idle", 0).unwrap().expect("live session");
    for _ in 0..1_000 {
        drop(host.subscribe("idle", 0).unwrap().expect("live session"));
    }
    assert_eq!(subscribers.lock().unwrap().len(), 1);
    drop(kept);
    assert_eq!(subscribers.lock().unwrap().len(), 0);
}

// ---------- 端到端：真的读线程 push + 扇出 ----------

/// 每次 read 阻塞等一个 chunk；发送端丢掉即 EOF。
struct FedReader(mpsc::Receiver<&'static str>);

impl Read for FedReader {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let Ok(chunk) = self.0.recv() else {
            return Ok(0);
        };
        buf[..chunk.len()].copy_from_slice(chunk.as_bytes());
        Ok(chunk.len())
    }
}

struct ExitedProcess;

impl PtyProcess for ExitedProcess {
    fn resize(&self, _: u16, _: u16) -> Result<()> {
        Ok(())
    }
    fn pid(&self) -> u32 {
        9
    }
    fn kill(&self) -> Result<()> {
        Ok(())
    }
    fn wait(&self) -> Result<ExitStatus> {
        #[cfg(unix)]
        use std::os::unix::process::ExitStatusExt;
        #[cfg(windows)]
        use std::os::windows::process::ExitStatusExt;
        Ok(ExitStatus::from_raw(0))
    }
}

struct NullSink;

impl OutputSink for NullSink {
    fn deliver(&self, _: &str, _: &str, _: Option<u64>, _: Option<TerminalGeometry>) -> bool {
        true
    }
    fn desync(&self, _: &str) {}
    fn exited(&self, _: &str, _: Option<i32>) {}
}

#[test]
fn subscription_continues_seamlessly_from_the_reader_thread() {
    let host = SessionHost::new();
    host.set_sink(Arc::new(NullSink));
    let io = HostIo::new("s1", 80, 24, 1 << 20, FlowMode::Disabled);
    let replay = io.replay_buffer.clone();
    let process: Arc<dyn PtyProcess> = Arc::new(ExitedProcess);
    let (writer_tx, _writer_rx) = mpsc::sync_channel(1);
    host.lock_sessions_recover().insert(
        "s1".into(),
        io.clone()
            .into_host_session(Arc::clone(&process), writer_tx.clone()),
    );
    let (feed, fed) = mpsc::channel();
    host.start_threads(
        SpawnSpec {
            session_id: "s1".into(),
            process,
            reader: Box::new(FedReader(fed)),
            writer_tx,
            io,
            #[cfg(windows)]
            disable_sanitize: true,
        },
        Vec::new,
        Vec::new,
    )
    .expect("threads start");

    feed.send("ab").unwrap();
    feed.send("cd").unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while replay.lock().unwrap().pushed_seq < 4 {
        assert!(Instant::now() < deadline, "reader never pushed");
        std::thread::sleep(Duration::from_millis(2));
    }

    let resumed = host.subscribe("s1", 2).unwrap().expect("live session");
    assert_eq!(delta(resumed.start), ("cd".into(), 4));
    let behind = host.subscribe("s1", 1).unwrap().expect("live session");
    assert_eq!(snapshot_end_seq(behind.start), 4);
    assert!(host.subscribe("missing", 0).unwrap().is_none());

    feed.send("ef").unwrap();
    assert_eq!(
        resumed.events.recv_timeout(Duration::from_secs(10)),
        Ok(chunk("ef", 6))
    );
    assert_eq!(
        behind.events.recv_timeout(Duration::from_secs(10)),
        Ok(chunk("ef", 6))
    );

    // EOF：读线程退出即断开订阅。
    drop(feed);
    assert_eq!(
        resumed.events.recv_timeout(Duration::from_secs(10)),
        Err(mpsc::RecvTimeoutError::Disconnected)
    );
}

// ---------- M2：kill 拆除期间（摘表 → bury → 置取消位）的尾段 ----------

/// 确定性交错：摘表 → bury → subscribe → 读线程迟到的 push → 读线程退出。
/// 订阅者必须收到迟到的 chunk，然后才断开；读线程关表之后的订阅立即断开。
#[test]
fn subscriber_registered_after_bury_receives_the_late_reader_push() {
    let host = SessionHost::new();
    let io = HostIo::new("s1", 80, 24, 1 << 20, FlowMode::Disabled);
    let replay = io.replay_buffer.clone();
    let subscribers = io.subscribers.clone();
    let (writer_tx, _writer_rx) = mpsc::sync_channel(1);
    host.lock_sessions_recover().insert(
        "s1".into(),
        io.into_host_session(Arc::new(ExitedProcess), writer_tx),
    );
    push_replay(&replay, &subscribers, "early");

    // kill 的宿主步骤（termination.rs 的顺序）：先摘表，再 bury，之后才 cancel_reader。
    let session = host
        .lock_sessions_recover()
        .remove("s1")
        .expect("live session");
    host.bury("s1", &session, 9);

    let late = host.subscribe("s1", 5).unwrap().expect("dead session");
    assert_eq!(delta(late.start), (String::new(), 5));
    // 读线程已过取消检查，push 最后一段（或退出时补的 carry 尾巴）。
    push_replay(&replay, &subscribers, "tail");
    session.cancel_reader();
    // 读线程退出（`CloseSubscribersOnExit`）。
    subscribers.lock().unwrap().close();

    assert_eq!(late.events.try_recv(), Ok(chunk("tail", 9)));
    assert_eq!(
        late.events.try_recv(),
        Err(mpsc::TryRecvError::Disconnected)
    );

    // 读线程关表之后：起点含尾段，`events` 立即断开。
    let after = host.subscribe("s1", 5).unwrap().expect("dead session");
    assert_eq!(delta(after.start), ("tail".into(), 9));
    assert_eq!(
        after.events.try_recv(),
        Err(mpsc::TryRecvError::Disconnected)
    );
}

/// 摘表到 bury 之间（会话既不在活跃表也不在 dead_buffers）订阅照样查得到、收得到尾段。
#[test]
fn subscribe_between_remove_and_bury_still_follows_the_reader() {
    let host = SessionHost::new();
    host.set_sink(Arc::new(NullSink));
    let io = HostIo::new("s1", 80, 24, 1 << 20, FlowMode::Disabled);
    let replay = io.replay_buffer.clone();
    let process: Arc<dyn PtyProcess> = Arc::new(ExitedProcess);
    let (writer_tx, _writer_rx) = mpsc::sync_channel(1);
    host.lock_sessions_recover().insert(
        "s1".into(),
        io.clone()
            .into_host_session(Arc::clone(&process), writer_tx.clone()),
    );
    let (feed, fed) = mpsc::channel();
    host.start_threads(
        SpawnSpec {
            session_id: "s1".into(),
            process,
            reader: Box::new(FedReader(fed)),
            writer_tx,
            io,
            #[cfg(windows)]
            disable_sanitize: true,
        },
        Vec::new,
        Vec::new,
    )
    .expect("threads start");
    feed.send("ab").unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while replay.lock().unwrap().pushed_seq < 2 {
        assert!(Instant::now() < deadline, "reader never pushed");
        std::thread::sleep(Duration::from_millis(2));
    }

    let session = host
        .lock_sessions_recover()
        .remove("s1")
        .expect("live session");
    let in_gap = host
        .subscribe("s1", 2)
        .unwrap()
        .expect("removed, not buried");
    assert_eq!(delta(in_gap.start), (String::new(), 2));
    feed.send("cd").unwrap();
    assert_eq!(
        in_gap.events.recv_timeout(Duration::from_secs(10)),
        Ok(chunk("cd", 4))
    );

    host.bury("s1", &session, 9);
    let after_bury = host.subscribe("s1", 4).unwrap().expect("buried");
    feed.send("ef").unwrap();
    for events in [&in_gap.events, &after_bury.events] {
        assert_eq!(
            events.recv_timeout(Duration::from_secs(10)),
            Ok(chunk("ef", 6))
        );
    }

    // 读线程退出：两个订阅都断开，之后的订阅立即断开。
    drop(feed);
    for events in [&in_gap.events, &after_bury.events] {
        assert_eq!(
            events.recv_timeout(Duration::from_secs(10)),
            Err(mpsc::RecvTimeoutError::Disconnected)
        );
    }
    let closed = host.subscribe("s1", 6).unwrap().expect("buried");
    assert_eq!(
        closed.events.try_recv(),
        Err(mpsc::TryRecvError::Disconnected)
    );
}
