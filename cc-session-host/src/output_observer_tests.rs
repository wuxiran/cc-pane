//! observer / 退出钩子的 panic 隔离（P11）：panic 的实现被禁用，读线程、回放、
//! 其余 observer 与 terminal-exit 照常。

use super::{ObserverCtx, ObserverSet, OutputObserver};
use crate::models::TerminalGeometry;
use crate::{ExitCtx, ExitHook, FlowMode, HostIo, OutputSink, SessionHost, SpawnSpec};
use anyhow::Result;
use cc_pty::{PtyProcess, ReaderIoWatch};
use std::collections::VecDeque;
use std::io::Read;
use std::process::ExitStatus;
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;

type Log = Arc<Mutex<Vec<String>>>;

/// 指定回调里 panic 的 observer；记录自己被调了几次。
struct PanickingObserver {
    panic_in_after_send: bool,
    calls: Log,
}

impl OutputObserver for PanickingObserver {
    fn name(&self) -> &'static str {
        "PanickingObserver"
    }

    fn on_chunk(&mut self, _ctx: &ObserverCtx<'_>, text: &str) {
        self.calls.lock().unwrap().push(format!("on_chunk:{text}"));
        if !self.panic_in_after_send {
            panic!("observer boom in on_chunk");
        }
    }

    fn after_send(&mut self, _ctx: &ObserverCtx<'_>) {
        self.calls.lock().unwrap().push("after_send".into());
        if self.panic_in_after_send {
            panic!("observer boom in after_send");
        }
    }
}

struct RecordingObserver {
    log: Log,
}

impl OutputObserver for RecordingObserver {
    fn name(&self) -> &'static str {
        "RecordingObserver"
    }

    fn on_chunk(&mut self, _ctx: &ObserverCtx<'_>, text: &str) {
        self.log.lock().unwrap().push(format!("on_chunk:{text}"));
    }

    fn after_send(&mut self, _ctx: &ObserverCtx<'_>) {
        self.log.lock().unwrap().push("after_send".into());
    }
}

#[test]
fn panicking_observer_is_disabled_and_the_rest_keep_running() {
    for panic_in_after_send in [false, true] {
        let panicking: Log = Arc::default();
        let before: Log = Arc::default();
        let after: Log = Arc::default();
        let mut set = ObserverSet::new(vec![
            Box::new(RecordingObserver {
                log: before.clone(),
            }),
            Box::new(PanickingObserver {
                panic_in_after_send,
                calls: panicking.clone(),
            }),
            Box::new(RecordingObserver { log: after.clone() }),
        ]);
        let watch = ReaderIoWatch::new();
        let ctx = ObserverCtx::new("s1", &watch);
        for chunk in ["a", "b"] {
            set.dispatch_chunk(&ctx, chunk);
            set.dispatch_after_send(&ctx);
        }

        let expected = ["on_chunk:a", "after_send", "on_chunk:b", "after_send"].map(String::from);
        assert_eq!(*before.lock().unwrap(), expected);
        // 排在 panic 者后面的 observer 在同一次 dispatch 里照样被调到。
        assert_eq!(*after.lock().unwrap(), expected);
        // 禁用后不再被调用（不复用它的状态）。
        let expected_panicking: &[&str] = if panic_in_after_send {
            &["on_chunk:a", "after_send"]
        } else {
            &["on_chunk:a"]
        };
        assert_eq!(*panicking.lock().unwrap(), expected_panicking);
    }
}

// ---------- 端到端：经 SessionHost::start_threads 跑真的读 / 合批 / 等待线程 ----------

/// 每次 read 吐一个预设 chunk，吐完返回 EOF。
struct ChunkReader(VecDeque<&'static [u8]>);

impl Read for ChunkReader {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let Some(chunk) = self.0.pop_front() else {
            return Ok(0);
        };
        buf[..chunk.len()].copy_from_slice(chunk);
        Ok(chunk.len())
    }
}

struct ExitedProcess;

impl PtyProcess for ExitedProcess {
    fn resize(&self, _: u16, _: u16) -> Result<()> {
        Ok(())
    }
    fn pid(&self) -> u32 {
        7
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

struct RecordingSink {
    delivered: Mutex<String>,
    exited: Mutex<Option<mpsc::Sender<Option<i32>>>>,
}

impl OutputSink for RecordingSink {
    fn deliver(&self, _: &str, batch: &str, _: Option<u64>, _: Option<TerminalGeometry>) -> bool {
        self.delivered.lock().unwrap().push_str(batch);
        true
    }
    fn desync(&self, _: &str) {}
    fn exited(&self, _: &str, exit_code: Option<i32>) {
        if let Some(tx) = self.exited.lock().unwrap().take() {
            let _ = tx.send(exit_code);
        }
    }
}

/// 指定阶段 panic 的退出钩子。
struct PanickingHook {
    phase: &'static str,
    log: Log,
}

impl PanickingHook {
    fn record(&self, phase: &'static str) {
        self.log.lock().unwrap().push(format!("panicking:{phase}"));
        if self.phase == phase {
            panic!("exit hook boom in {phase}");
        }
    }
}

impl ExitHook for PanickingHook {
    fn name(&self) -> &'static str {
        "PanickingHook"
    }
    fn on_drained(&mut self, _: &ExitCtx<'_>) {
        self.record("on_drained");
    }
    fn before_exit_event(&mut self, _: &ExitCtx<'_>) {
        self.record("before_exit_event");
    }
    fn after_exit_event(&mut self, _: &ExitCtx<'_>) {
        self.record("after_exit_event");
    }
}

struct RecordingHook {
    log: Log,
}

impl ExitHook for RecordingHook {
    fn name(&self) -> &'static str {
        "RecordingHook"
    }
    fn on_drained(&mut self, _: &ExitCtx<'_>) {
        self.log.lock().unwrap().push("recording:on_drained".into());
    }
    fn before_exit_event(&mut self, _: &ExitCtx<'_>) {
        self.log
            .lock()
            .unwrap()
            .push("recording:before_exit_event".into());
    }
    fn after_exit_event(&mut self, _: &ExitCtx<'_>) {
        self.log
            .lock()
            .unwrap()
            .push("recording:after_exit_event".into());
    }
}

#[test]
fn panics_do_not_stop_output_replay_or_terminal_exit() {
    for hook_panic_phase in ["on_drained", "before_exit_event", "after_exit_event"] {
        let (exited_tx, exited_rx) = mpsc::channel();
        let sink = Arc::new(RecordingSink {
            delivered: Mutex::new(String::new()),
            exited: Mutex::new(Some(exited_tx)),
        });
        let host = SessionHost::new();
        host.set_sink(sink.clone());
        let io = HostIo::new("s1", 80, 24, 1 << 20, FlowMode::Disabled);
        let replay = io.replay_buffer.clone();
        let (writer_tx, _writer_rx) = mpsc::sync_channel(1);
        let observed: Log = Arc::default();
        let hook_log: Log = Arc::default();
        let observer_log = observed.clone();
        let hooks_log = hook_log.clone();

        host.start_threads(
            SpawnSpec {
                session_id: "s1".into(),
                process: Arc::new(ExitedProcess),
                reader: Box::new(ChunkReader(VecDeque::from([
                    b"one ".as_slice(),
                    b"two ".as_slice(),
                    b"three".as_slice(),
                ]))),
                writer_tx,
                io,
                #[cfg(windows)]
                disable_sanitize: true,
            },
            move || {
                vec![
                    Box::new(PanickingObserver {
                        panic_in_after_send: false,
                        calls: Arc::default(),
                    }),
                    Box::new(RecordingObserver { log: observer_log }),
                ]
            },
            move || {
                vec![
                    Box::new(PanickingHook {
                        phase: hook_panic_phase,
                        log: hooks_log.clone(),
                    }),
                    Box::new(RecordingHook { log: hooks_log }),
                ]
            },
        )
        .expect("threads start");

        let exit_code = exited_rx
            .recv_timeout(Duration::from_secs(10))
            .expect("terminal-exit must be emitted despite the panics");
        assert_eq!(exit_code, Some(0));

        assert_eq!(*sink.delivered.lock().unwrap(), "one two three");
        assert_eq!(replay.lock().unwrap().snapshot().data, "one two three");
        assert_eq!(
            *observed.lock().unwrap(),
            [
                "on_chunk:one ",
                "after_send",
                "on_chunk:two ",
                "after_send",
                "on_chunk:three",
                "after_send",
            ]
            .map(String::from)
        );

        // after_exit_event 在 exited 之后跑：等等待线程把它跑完。
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while !hook_log
            .lock()
            .unwrap()
            .iter()
            .any(|entry| entry == "recording:after_exit_event")
        {
            assert!(std::time::Instant::now() < deadline, "hooks never finished");
            std::thread::sleep(Duration::from_millis(5));
        }
        let phases = ["on_drained", "before_exit_event", "after_exit_event"];
        let panic_at = phases.iter().position(|p| *p == hook_panic_phase).unwrap();
        let mut expected = Vec::new();
        for (index, phase) in phases.iter().enumerate() {
            // panic 的钩子跑到 panic 那个阶段为止，之后的阶段跳过。
            if index <= panic_at {
                expected.push(format!("panicking:{phase}"));
            }
            expected.push(format!("recording:{phase}"));
        }
        assert_eq!(*hook_log.lock().unwrap(), expected, "{hook_panic_phase}");
    }
}

// ---------- name() 自身 panic（M4）：同样在隔离边界内，按回调 panic 处理 ----------

/// `name()` panic 的 observer：记录 on_chunk / after_send 是否被调到。
struct PanickingNameObserver {
    calls: Log,
}

impl OutputObserver for PanickingNameObserver {
    fn name(&self) -> &'static str {
        panic!("observer boom in name");
    }

    fn on_chunk(&mut self, _ctx: &ObserverCtx<'_>, text: &str) {
        self.calls.lock().unwrap().push(format!("on_chunk:{text}"));
    }

    fn after_send(&mut self, _ctx: &ObserverCtx<'_>) {
        self.calls.lock().unwrap().push("after_send".into());
    }
}

/// `name()` panic 的退出钩子：记录各阶段是否被调到。
struct PanickingNameHook {
    log: Log,
}

impl ExitHook for PanickingNameHook {
    fn name(&self) -> &'static str {
        panic!("exit hook boom in name");
    }
    fn on_drained(&mut self, _: &ExitCtx<'_>) {
        self.log.lock().unwrap().push("panicking:on_drained".into());
    }
    fn before_exit_event(&mut self, _: &ExitCtx<'_>) {
        self.log
            .lock()
            .unwrap()
            .push("panicking:before_exit_event".into());
    }
    fn after_exit_event(&mut self, _: &ExitCtx<'_>) {
        self.log
            .lock()
            .unwrap()
            .push("panicking:after_exit_event".into());
    }
}

#[test]
fn observer_whose_name_panics_is_disabled_and_the_rest_keep_running() {
    let panicking: Log = Arc::default();
    let before: Log = Arc::default();
    let after: Log = Arc::default();
    let mut set = ObserverSet::new(vec![
        Box::new(RecordingObserver {
            log: before.clone(),
        }),
        Box::new(PanickingNameObserver {
            calls: panicking.clone(),
        }),
        Box::new(RecordingObserver { log: after.clone() }),
    ]);
    let watch = ReaderIoWatch::new();
    let ctx = ObserverCtx::new("s1", &watch);
    for chunk in ["a", "b"] {
        set.dispatch_chunk(&ctx, chunk);
        set.dispatch_after_send(&ctx);
    }

    let expected = ["on_chunk:a", "after_send", "on_chunk:b", "after_send"].map(String::from);
    assert_eq!(*before.lock().unwrap(), expected);
    assert_eq!(*after.lock().unwrap(), expected);
    // name() 一 panic 就被禁用：它的回调一次都没被调到。
    assert!(panicking.lock().unwrap().is_empty());
}

#[test]
fn name_panics_do_not_stop_output_or_terminal_exit() {
    let (exited_tx, exited_rx) = mpsc::channel();
    let sink = Arc::new(RecordingSink {
        delivered: Mutex::new(String::new()),
        exited: Mutex::new(Some(exited_tx)),
    });
    let host = SessionHost::new();
    host.set_sink(sink.clone());
    let io = HostIo::new("s1", 80, 24, 1 << 20, FlowMode::Disabled);
    let replay = io.replay_buffer.clone();
    let (writer_tx, _writer_rx) = mpsc::sync_channel(1);
    let observed: Log = Arc::default();
    let panicking_observer: Log = Arc::default();
    let hook_log: Log = Arc::default();
    let observer_log = observed.clone();
    let panicking_observer_log = panicking_observer.clone();
    let hooks_log = hook_log.clone();

    host.start_threads(
        SpawnSpec {
            session_id: "s1".into(),
            process: Arc::new(ExitedProcess),
            reader: Box::new(ChunkReader(VecDeque::from([
                b"one ".as_slice(),
                b"two".as_slice(),
            ]))),
            writer_tx,
            io,
            #[cfg(windows)]
            disable_sanitize: true,
        },
        move || {
            vec![
                Box::new(PanickingNameObserver {
                    calls: panicking_observer_log,
                }),
                Box::new(RecordingObserver { log: observer_log }),
            ]
        },
        move || {
            vec![
                Box::new(PanickingNameHook {
                    log: hooks_log.clone(),
                }),
                Box::new(RecordingHook { log: hooks_log }),
            ]
        },
    )
    .expect("threads start");

    let exit_code = exited_rx
        .recv_timeout(Duration::from_secs(10))
        .expect("terminal-exit must be emitted despite name() panics");
    assert_eq!(exit_code, Some(0));

    assert_eq!(*sink.delivered.lock().unwrap(), "one two");
    assert_eq!(replay.lock().unwrap().snapshot().data, "one two");
    assert_eq!(
        *observed.lock().unwrap(),
        ["on_chunk:one ", "after_send", "on_chunk:two", "after_send"].map(String::from)
    );
    assert!(panicking_observer.lock().unwrap().is_empty());

    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while !hook_log
        .lock()
        .unwrap()
        .iter()
        .any(|entry| entry == "recording:after_exit_event")
    {
        assert!(std::time::Instant::now() < deadline, "hooks never finished");
        std::thread::sleep(Duration::from_millis(5));
    }
    // name() panic 的钩子一个阶段都不跑；其余钩子三个阶段照常。
    assert_eq!(
        *hook_log.lock().unwrap(),
        [
            "recording:on_drained",
            "recording:before_exit_event",
            "recording:after_exit_event",
        ]
        .map(String::from)
    );
}
