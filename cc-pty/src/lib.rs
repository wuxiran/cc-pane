//! PTY 抽象层 — 全平台统一使用 portable-pty
//!
//! 提供统一的 `spawn_pty()` 入口，Windows/macOS/Linux 均使用 portable-pty。
//! portable-pty 在 Windows 上内部使用 ConPTY，无需自研绑定。

use crate::resource_policy::{PolicyOutcome, SessionResourcePolicy};
use anyhow::{anyhow, Result};
use cc_panes_paths::simplify_path;
use portable_pty::{native_pty_system, CommandBuilder, PtySize};

pub mod command;
pub mod resource_policy;

#[cfg(windows)]
mod job;
pub mod job_events;
mod read_watch;
#[cfg(unix)]
mod unix_priority;
pub use job_events::{JobMemoryCallback, JobMemoryNotification};
pub mod thread;
pub use read_watch::ReaderIoWatch;
use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::ExitStatus;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// PTY 创建配置
pub struct PtyConfig {
    pub cols: u16,
    pub rows: u16,
    pub cwd: PathBuf,
    pub command: String,
    pub args: Vec<String>,
    pub env: HashMap<String, String>,
    /// 需要从继承环境中移除的变量名列表
    pub env_remove: Vec<String>,
    /// 会话级资源策略（降优先级 / CPU 权重）。
    ///
    /// 刻意不给 `PtyConfig` 加 `Default`：`cols`/`rows` 默认 0 会 spawn 出 0×0
    /// 终端，是个安静的陷阱。字面量构造点只有 3 处，显式写出来更安全。
    pub resource_policy: SessionResourcePolicy,
    /// Job 内存通知水位越线回调（W5）。只有 `resource_policy.memory_notify_bytes` 为
    /// `Some` 且本字段为 `Some` 时才登记完成端口；非 Windows 忽略。
    pub on_job_memory_notify: Option<JobMemoryCallback>,
}

/// PTY 创建后返回的三件套（所有权一次性转移）
pub struct PtySpawnResult {
    /// 进程控制句柄（Arc 共享，session 和 wait 线程各持一份）
    pub process: Arc<dyn PtyProcess>,
    pub reader: Box<dyn Read + Send>,
    pub writer: Box<dyn Write + Send>,
    /// 启动时资源策略的下发结果。`None` = 该通道不涉及本机进程策略（SSH）。
    /// 调用方必须把它带进会话状态（docs/45：降级必须可见，只 warn 等于静默）。
    pub policy_outcome: Option<PolicyOutcome>,
}

/// PTY 进程控制接口（不含 I/O）
///
/// 所有方法均为 `&self`，内部使用 Mutex 实现线程安全。
/// 这样 session（resize/kill）和 wait 线程可以通过 `Arc<dyn PtyProcess>` 共享。
pub trait PtyProcess: Send + Sync {
    fn resize(&self, cols: u16, rows: u16) -> Result<()>;
    fn pid(&self) -> u32;
    fn wait(&self) -> Result<ExitStatus>;
    fn kill(&self) -> Result<()>;

    /// 对运行中的会话重新下发资源策略（"降优先级"这一档干预，低于杀进程）。
    ///
    /// 默认返回 `Unsupported`，实现者按需覆盖——这样新增实现不会被迫关心资源策略。
    fn set_resource_policy(&self, _policy: &SessionResourcePolicy) -> Result<PolicyOutcome> {
        Ok(PolicyOutcome::Unsupported)
    }

    /// 重新武装 Job 内存通知水位（通知限每次 set 只触发一次）。上层确认树内存回落后
    /// 调用。默认 no-op：非 Windows / SSH / 测试桩没有水位可重设。
    fn rearm_job_memory_notify(&self) -> Result<()> {
        Ok(())
    }

    /// tty 是否处在**真 cooked 模式**（`ECHO` 且 `ICANON` 同时开着）。
    ///
    /// 前端会代答终端查询（CPR / DA / kitty keyboard / OSC 颜色）。这些回复写进 PTY
    /// master 后，回显与可读性由两个位共同决定——实测四种组合：
    ///
    /// | ECHO | ICANON | 被回显 | slave 读得到 |
    /// |------|--------|--------|--------------|
    /// | on   | on     | 是     | **否**（行缓冲在等换行，回复里没有） |
    /// | on   | off    | 是     | 是 |
    /// | off  | 任意   | 否     | 是 |
    ///
    /// 只有第一行该抑制：回复既变成屏幕垃圾、程序又根本读不到，写下去纯属有害。
    /// **`ECHO` 单独为真不够**——第二行同样会回显，但程序确实收得到；那里抑制就是
    /// 把它正等着的回复吞掉，等于制造永久阻塞，比一串可见垃圾严重得多。程序分两次
    /// `tcsetattr` 切模式（先关 ICANON 再关 ECHO）时中间那一瞬正是这个组合。
    ///
    /// `None` = 无从判断（非 Unix、SSH 通道、测试桩）。调用方此时**不应**抑制，
    /// 维持既有行为，不拿"不知道"当"是"。
    fn cooked_echo_enabled(&self) -> Option<bool> {
        None
    }

    /// 内核/ConPTY 当前登记的 cols×rows。Kick-resize 用；拿不到就不要瞎踢。
    fn pty_size(&self) -> Option<(u16, u16)> {
        None
    }

    /// Signal end of output after the child exits, while its reader is still draining.
    fn close_output(&self) {}
}

/// portable-pty 包装的 PTY 进程（全平台通用）
struct PortablePtyProcess {
    child: Mutex<Box<dyn portable_pty::Child + Send + Sync>>,
    master: Mutex<Option<Box<dyn portable_pty::MasterPty + Send>>>,
    /// 使用 AtomicBool 消除 wait() 和 kill() 之间的锁竞态
    exited: AtomicBool,
    /// 创建时存储 PID，kill() 通过 OS API 按 PID 终止，绕过 child 锁死锁
    pid: u32,
    #[cfg(unix)]
    inherited_nice: Option<i32>,
    /// Windows：KILL_ON_JOB_CLOSE Job Object。宿主进程异常终止时由 OS 回收
    /// 句柄并击杀整棵子进程树（taskkill 只覆盖显式 kill 路径）。
    /// 同时承载会话级资源策略（优先级 / CPU 权重），见 `set_resource_policy`。
    #[cfg(windows)]
    job: Option<job::ProcessJob>,
    #[cfg(windows)]
    process_handle: Option<job::ProcessHandle>,
}

impl PtyProcess for PortablePtyProcess {
    /// 同步读一次 master 的 termios。
    ///
    /// **刻意不做异步探测。** Orca 在这条路上栽过一次（#15559）：改成异步 fork `stty`
    /// 后，同一轮里更晚写出的回复会超车更早的，探测器因此放弃、tty 里残留 ESC，
    /// 下一个程序（gh auth login）直接报 escape-sequence error 死掉。`tcgetattr` 本身
    /// 是亚微秒级的 ioctl，没有任何理由把它推迟。
    #[cfg(unix)]
    fn cooked_echo_enabled(&self) -> Option<bool> {
        use std::os::fd::RawFd;

        let master = self.master.lock().ok()?;
        let fd: RawFd = master.as_ref()?.as_raw_fd()?;
        let mut termios = std::mem::MaybeUninit::<libc::termios>::uninit();
        // SAFETY: fd 由 master 持有、在本次调用期间有效；tcgetattr 只读不改。
        if unsafe { libc::tcgetattr(fd, termios.as_mut_ptr()) } != 0 {
            return None;
        }
        // SAFETY: tcgetattr 返回 0 即已完成初始化。
        let termios = unsafe { termios.assume_init() };
        let cooked_echo = libc::ECHO | libc::ICANON;
        Some(termios.c_lflag & cooked_echo == cooked_echo)
    }

    fn resize(&self, cols: u16, rows: u16) -> Result<()> {
        let master = self
            .master
            .lock()
            .map_err(|_| anyhow!("master lock poisoned"))?;
        master
            .as_ref()
            .ok_or_else(|| anyhow!("PTY is closed"))?
            .resize(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })?;
        Ok(())
    }

    fn pid(&self) -> u32 {
        self.pid
    }

    fn pty_size(&self) -> Option<(u16, u16)> {
        let master = self.master.lock().ok()?;
        let size = master.as_ref()?.get_size().ok()?;
        Some((size.cols, size.rows))
    }

    fn close_output(&self) {
        // Drop outside the lock: ClosePseudoConsole may wait for the reader to drain.
        let master = self.master.lock().ok().and_then(|mut master| master.take());
        drop(master);
    }

    fn rearm_job_memory_notify(&self) -> Result<()> {
        #[cfg(windows)]
        {
            if let Some(job) = self.job.as_ref() {
                return job.rearm_memory_notify();
            }
        }
        Ok(())
    }

    fn set_resource_policy(&self, policy: &SessionResourcePolicy) -> Result<PolicyOutcome> {
        #[cfg(windows)]
        {
            match self.job.as_ref() {
                Some(job) => job.reapply_policy(policy),
                // Job 创建当初就失败了（权限受限），没有可调的载体。
                None => Ok(PolicyOutcome::Unsupported),
            }
        }
        #[cfg(unix)]
        {
            Ok(unix_priority::apply(self.pid, self.inherited_nice, policy))
        }
        #[cfg(not(any(windows, unix)))]
        {
            let _ = policy;
            Ok(PolicyOutcome::Unsupported)
        }
    }

    fn wait(&self) -> Result<ExitStatus> {
        let mut child = self
            .child
            .lock()
            .map_err(|_| anyhow!("child lock poisoned"))?;
        let status = child.wait()?;
        self.exited.store(true, Ordering::Release);

        #[cfg(unix)]
        {
            use std::os::unix::process::ExitStatusExt;
            Ok(ExitStatus::from_raw((status.exit_code() as i32) << 8))
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::ExitStatusExt;
            Ok(ExitStatus::from_raw(status.exit_code()))
        }
    }

    fn kill(&self) -> Result<()> {
        #[cfg(windows)]
        {
            if let Some(job) = self.job.as_ref() {
                return job.terminate();
            }
            if self.exited.load(Ordering::Acquire) {
                return Ok(());
            }
            return self
                .process_handle
                .as_ref()
                .ok_or_else(|| anyhow!("No retained process handle"))?
                .terminate();
        }
        #[cfg(unix)]
        {
            if self.exited.load(Ordering::Acquire) {
                return Ok(());
            }
            // Only the wait owner reaps the child; this path sends a termination signal.
            kill_process_by_pid(self.pid)
        }
    }
}

/// 创建 PTY 进程（全平台统一入口）
///
/// **不校验 cwd**：portable-pty 遇到无效 cwd 会静默回落到别的目录，调用方必须先校验。
/// `cc_panes_core::pty::spawn_pty` 包了这一层（`validate_spawn_cwd` 返回带错误码的
/// `AppError`，上层要 downcast），业务代码应走那个入口。
pub fn spawn_pty(config: PtyConfig) -> Result<PtySpawnResult> {
    #[cfg_attr(not(any(windows, unix)), allow(unused_variables))]
    let policy = config.resource_policy;
    #[cfg_attr(not(windows), allow(unused_variables))]
    let on_job_memory_notify = config.on_job_memory_notify;
    let pty_system = native_pty_system();
    let pair = pty_system.openpty(PtySize {
        rows: config.rows,
        cols: config.cols,
        pixel_width: 0,
        pixel_height: 0,
    })?;

    let mut cmd = if config.command.is_empty() {
        CommandBuilder::new_default_prog()
    } else {
        let mut c = CommandBuilder::new(&config.command);
        for arg in &config.args {
            c.arg(arg);
        }
        c
    };

    // 兜底闸门：cmd.exe 拒绝 `\\?\` cwd 并静默回落 C:\Windows，任何上游漏网都在此拦下。
    // 非 Windows 平台为 no-op。见 docs/35-unc-path-contamination.md。
    cmd.cwd(simplify_path(&config.cwd));
    for key in env_remove_keys(config.env_remove) {
        cmd.env_remove(key);
    }
    for (key, value) in &config.env {
        cmd.env(key, value);
    }

    let child = pair.slave.spawn_command(cmd)?;
    let pid = child.process_id().unwrap_or(0) as u32;
    #[cfg(windows)]
    let process_handle = job::ProcessHandle::open(pid).ok();
    let reader = pair.master.try_clone_reader()?;
    let writer = pair.master.take_writer()?;

    // Windows：把子进程挂进 KILL_ON_JOB_CLOSE Job，宿主暴毙时由内核清树。
    // Job 分配失败时仍保留子进程句柄，显式 kill 不按可复用的 PID 查找进程。
    // 资源策略在同一处下发，但失败只降级、不影响孤儿防护（见 job::create_for_with_policy）。
    #[cfg(windows)]
    let (job, policy_outcome) = if pid != 0 {
        match job::ProcessJob::create_for_with_policy(pid, &policy, on_job_memory_notify) {
            Ok((j, outcome)) => {
                // 降级必须可见：静默失败 = 用户以为限制生效、实际裸奔（docs/45 教训）。
                // 日志之外还随 PtySpawnResult 带回，进 SessionStatusInfo 给前端看。
                if let PolicyOutcome::Degraded { reason } = &outcome {
                    tracing::warn!(
                        pid,
                        reason = %reason,
                        "resource policy degraded (session still started)"
                    );
                }
                (Some(j), Some(outcome))
            }
            Err(e) => {
                tracing::warn!("ProcessJob create failed for pid {pid} (non-fatal): {e}");
                (
                    None,
                    Some(PolicyOutcome::degraded(format!("job object: {e}"))),
                )
            }
        }
    } else {
        (None, Some(PolicyOutcome::Unsupported))
    };

    #[cfg(unix)]
    let inherited_nice = unix_priority::read(pid).ok();
    #[cfg(unix)]
    let policy_outcome = Some(unix_priority::apply(pid, inherited_nice, &policy));
    #[cfg(not(any(windows, unix)))]
    let policy_outcome = Some(PolicyOutcome::Unsupported);

    Ok(PtySpawnResult {
        process: Arc::new(PortablePtyProcess {
            child: Mutex::new(child),
            master: Mutex::new(Some(pair.master)),
            exited: AtomicBool::new(false),
            pid,
            #[cfg(unix)]
            inherited_nice,
            #[cfg(windows)]
            job,
            #[cfg(windows)]
            process_handle,
        }),
        reader,
        writer,
        policy_outcome,
    })
}

#[cfg(unix)]
fn unix_nice_target(current: i32, increment: i8) -> i32 {
    current.saturating_add(i32::from(increment)).min(19)
}

fn env_remove_keys(mut env_remove: Vec<String>) -> Vec<String> {
    for key in ["NO_COLOR", "NODE_DISABLE_COLORS"] {
        if !env_remove.iter().any(|existing| existing == key) {
            env_remove.push(key.to_string());
        }
    }
    env_remove
}

#[cfg(test)]
#[allow(clippy::items_after_test_module)]
mod tests;

/// 跨平台按 PID 终止进程树
///
/// - Windows: 使用 `taskkill /T /F /PID` 递归杀死整个进程树
/// - Unix: 先尝试 `killpg` 杀进程组，失败则回退到杀单进程
fn kill_process_by_pid(pid: u32) -> Result<()> {
    if pid == 0 {
        return Err(anyhow!("invalid pid 0, cannot kill"));
    }

    #[cfg(windows)]
    {
        use crate::command::no_window_command;

        // taskkill /T = 杀进程树, /F = 强制终止
        let output = no_window_command("taskkill")
            .args(["/T", "/F", "/PID", &pid.to_string()])
            .output();
        match output {
            Ok(o) if o.status.success() => Ok(()),
            Ok(o) => {
                let stderr = String::from_utf8_lossy(&o.stderr);
                // 进程已不存在时 taskkill 返回非零但不算错误
                if stderr.contains("not found") || stderr.contains("找不到") {
                    Ok(())
                } else {
                    Err(anyhow!(
                        "taskkill failed for pid {}: {}",
                        pid,
                        stderr.trim()
                    ))
                }
            }
            Err(e) => Err(anyhow!("taskkill spawn failed: {}", e)),
        }
    }

    #[cfg(unix)]
    {
        let pgid = -(pid as i32);
        let spid = pid as i32;

        // 先 SIGTERM 请求优雅退出
        let term_ret = unsafe { libc::kill(pgid, libc::SIGTERM) };
        if term_ret != 0 {
            let err = std::io::Error::last_os_error();
            if err.raw_os_error() == Some(libc::ESRCH) {
                return Ok(());
            }
            // 进程组不存在，尝试单进程 SIGTERM
            let ret2 = unsafe { libc::kill(spid, libc::SIGTERM) };
            if ret2 != 0 {
                let err2 = std::io::Error::last_os_error();
                if err2.raw_os_error() == Some(libc::ESRCH) {
                    return Ok(());
                }
                return Err(anyhow!("kill({}) SIGTERM failed: {}", pid, err2));
            }
        }

        // 等待 100ms 让进程响应 SIGTERM
        std::thread::sleep(std::time::Duration::from_millis(100));

        // 检查进程是否已退出，未退出则 SIGKILL 强制终止
        let check = unsafe { libc::kill(spid, 0) };
        if check == 0 {
            // 进程仍存在，SIGKILL
            let _ = unsafe { libc::kill(pgid, libc::SIGKILL) };
            // 进程组杀失败也尝试单进程
            let _ = unsafe { libc::kill(spid, libc::SIGKILL) };
        }

        Ok(())
    }
}

/// 供经过业务层安全校验的进程树清理复用。
pub fn kill_process_tree_by_pid(pid: u32) -> Result<()> {
    kill_process_by_pid(pid)
}

#[cfg(all(test, windows))]
mod completion_tests;
