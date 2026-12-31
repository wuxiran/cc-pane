//! Bounded diagnostic logging. Formatting threads never perform disk or stderr I/O.
use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{
    atomic::{AtomicU64, Ordering},
    mpsc, Arc,
};
use std::time::Duration;

const MAX_FILE_BYTES: u64 = 10_000_000;
const RETAINED_FILES: usize = 5; // 当前文件 + 四份归档
const MAX_EVENT_BYTES: usize = 16 * 1024;
const QUEUE_EVENTS: usize = 1024;

/// 日志在文件之外还写到哪条标准流。选没人读的管道会把日志线程写堵，按进程的启动方式选。
#[derive(Clone, Copy)]
pub enum Console {
    Stdout,
    Stderr,
}
impl Console {
    fn write(self, bytes: &[u8]) {
        let _ = match self {
            Self::Stdout => io::stdout().write_all(bytes),
            Self::Stderr => io::stderr().write_all(bytes),
        };
    }
}

enum Message {
    Event(Vec<u8>),
    File(RollingLog),
    Flush(mpsc::SyncSender<()>),
}
#[derive(Clone)]
struct LogWriter {
    tx: mpsc::SyncSender<Message>,
    dropped: Arc<AtomicU64>,
}
struct EventWriter {
    logger: LogWriter,
    bytes: Vec<u8>,
}
impl Write for EventWriter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let remaining = MAX_EVENT_BYTES.saturating_sub(self.bytes.len());
        self.bytes
            .extend_from_slice(&bytes[..bytes.len().min(remaining)]);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
impl Drop for EventWriter {
    fn drop(&mut self) {
        if !self.bytes.is_empty()
            && self
                .logger
                .tx
                .try_send(Message::Event(std::mem::take(&mut self.bytes)))
                .is_err()
        {
            self.logger.dropped.fetch_add(1, Ordering::Relaxed);
        }
    }
}
impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for LogWriter {
    type Writer = EventWriter;
    fn make_writer(&'a self) -> Self::Writer {
        EventWriter {
            logger: self.clone(),
            bytes: Vec::new(),
        }
    }
}

pub struct LogGuard(LogWriter);
impl Drop for LogGuard {
    fn drop(&mut self) {
        let (tx, rx) = mpsc::sync_channel(1);
        if self.0.tx.try_send(Message::Flush(tx)).is_ok() {
            let _ = rx.recv_timeout(Duration::from_secs(2));
        }
    }
}

struct RollingLog {
    path: PathBuf,
    file: Option<File>,
    bytes: u64,
    max_bytes: u64,
}
impl RollingLog {
    fn open(path: PathBuf, max_bytes: u64) -> io::Result<Self> {
        let file = OpenOptions::new().create(true).append(true).open(&path)?;
        let bytes = file.metadata()?.len();
        Ok(Self {
            path,
            file: Some(file),
            bytes,
            max_bytes,
        })
    }
    fn archive(&self, index: usize) -> PathBuf {
        self.path.with_extension(format!("log.{index}"))
    }
    fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        if self.bytes + bytes.len() as u64 > self.max_bytes {
            drop(self.file.take());
            for index in (1..RETAINED_FILES).rev() {
                let dest = self.archive(index);
                if dest.exists() {
                    std::fs::remove_file(&dest)?;
                }
                let source = if index == 1 {
                    self.path.clone()
                } else {
                    self.archive(index - 1)
                };
                if source.exists() {
                    std::fs::rename(source, dest)?;
                }
            }
            self.bytes = 0;
        }
        if self.file.is_none() {
            self.file = Some(
                OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&self.path)?,
            );
        }
        self.file.as_mut().unwrap().write_all(bytes)?;
        self.bytes += bytes.len() as u64;
        Ok(())
    }
}

impl LogGuard {
    /// 从现在起同时写进 `<data_dir>/logs/<file_name>`（按大小轮转）。打不开时只留标准流，不影响进程。
    pub fn log_to(&self, data_dir: &Path, file_name: &str) {
        let dir = data_dir.join("logs");
        match std::fs::create_dir_all(&dir)
            .and_then(|()| RollingLog::open(dir.join(file_name), MAX_FILE_BYTES))
        {
            Ok(log) => {
                let _ = self.0.tx.send(Message::File(log));
            }
            Err(error) => tracing::warn!(%error, file_name, "file logging unavailable"),
        }
    }
}

/// 装上全局日志。落盘另调 [`LogGuard::log_to`]；返回值要留到进程结束。
pub fn init(default_filter: &str, console: Console) -> io::Result<LogGuard> {
    let (tx, rx) = mpsc::sync_channel(QUEUE_EVENTS);
    let dropped = Arc::new(AtomicU64::new(0));
    let dropped_worker = dropped.clone();
    std::thread::Builder::new()
        .name("cc-panes-log".into())
        .spawn(move || run_writer(rx, &dropped_worker, console))?;
    let writer = LogWriter { tx, dropped };
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| default_filter.into());
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_ansi(false)
        .with_writer(writer.clone())
        .init();
    Ok(LogGuard(writer))
}

fn run_writer(rx: mpsc::Receiver<Message>, dropped: &AtomicU64, console: Console) {
    let mut log: Option<RollingLog> = None;
    while let Ok(message) = rx.recv() {
        match message {
            Message::File(file) => log = Some(file),
            Message::Event(bytes) => {
                let dropped = dropped.swap(0, Ordering::Relaxed);
                let text = String::from_utf8_lossy(&bytes);
                console.write(text.as_bytes());
                if let Some(log) = log.as_mut() {
                    if dropped > 0 {
                        let _ = log.write(
                            format!("diagnostic log queue dropped {dropped} events\n").as_bytes(),
                        );
                    }
                    if let Err(error) = log.write(text.as_bytes()) {
                        console.write(format!("diagnostic log: {error}\n").as_bytes());
                    }
                }
            }
            Message::Flush(done) => {
                if let Some(file) = log.as_mut().and_then(|log| log.file.as_mut()) {
                    let _ = file.flush();
                }
                let _ = done.send(());
            }
        }
    }
}

#[cfg(test)]
#[path = "diagnostic_log_tests.rs"]
mod tests;
