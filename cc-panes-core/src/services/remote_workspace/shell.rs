//! 一台 SSH 机器上的命令执行与 SFTP。连接空闲时复用；并发调用各用一条，长命令不挡住读文件。

use std::io::{ErrorKind, Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use cc_panes_paths::posix_quote;
use ssh2::{Channel, FileStat, Session};

use super::paths::{sftp_path, RemoteRoot};
use crate::models::SshMachine;
use crate::services::SshConnectionService;

const QUICK: Duration = Duration::from_secs(30);
const MAX_IDLE: usize = 3;
/// 每个输出流保留的上限；超出部分丢掉中间，头尾都留。
const KEEP: usize = 24 * 1024;

/// 停掉远端命令后，再等这么久收尾输出。
const DRAIN: Duration = Duration::from_secs(3);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Exited(i32),
    /// 被信号终止（崩溃、内存不足、被人 kill），没有退出码。
    Signaled(String),
    /// `stopped` = 确认远端进程已结束。
    TimedOut {
        stopped: bool,
    },
    Cancelled {
        stopped: bool,
    },
}

#[derive(Debug)]
pub struct ExecResult {
    pub outcome: Outcome,
    pub stdout: String,
    pub stderr: String,
}

impl ExecResult {
    pub fn succeeded(&self) -> bool {
        self.outcome == Outcome::Exited(0)
    }
}

/// 一次工具调用的取消标志：Esc 或 Claude 退出时置位，远端命令随之结束。
#[derive(Clone, Default)]
pub struct Cancel(Arc<AtomicBool>);

impl Cancel {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Release);
    }
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
}

/// 脚本由谁执行。
#[derive(Clone, Copy, PartialEq, Eq)]
enum Runner {
    /// 我们自己的脚本：`/bin/sh`，不加载用户的登录配置。
    Internal,
    /// 用户的命令：登录 shell，PATH 等与他自己登录时一致。
    Login,
}

pub struct RemoteShell {
    connection: Arc<SshConnectionService>,
    machine: SshMachine,
    idle: Mutex<Vec<Session>>,
}

impl RemoteShell {
    pub fn new(connection: Arc<SshConnectionService>, machine: SshMachine) -> Self {
        Self {
            connection,
            machine,
            idle: Mutex::new(Vec::new()),
        }
    }

    fn connect(&self) -> Result<Session> {
        self.connection
            .connect_machine(&self.machine)
            .with_context(|| format!("Cannot connect to {}", self.machine.name))
    }

    /// 取一条可用连接：空闲的先用 keepalive 探活，断了就新建。
    fn session(&self) -> Result<Session> {
        while let Some(session) = self.idle.lock().ok().and_then(|mut idle| idle.pop()) {
            session.set_blocking(true);
            // 只有真的走一次往返才知道连接还在
            if session
                .channel_session()
                .is_ok_and(|mut channel| channel.close().is_ok())
            {
                return Ok(session);
            }
        }
        self.connect()
    }

    fn release(&self, session: Session) {
        session.set_blocking(true);
        if let Ok(mut idle) = self.idle.lock() {
            if idle.len() < MAX_IDLE {
                idle.push(session);
            }
        }
    }

    /// 只用来展开 `~`：之后用哪种脚本一律看根路径的形态（[`RemoteRoot::is_windows`]）。
    /// Windows 装了 Git / MSYS2 时也有 `uname`，要看它报的系统名。
    fn probe_windows(&self) -> Result<bool> {
        let session = self.session()?;
        let raw = exec(&session, "uname -s", b"", QUICK, &Cancel::default(), |_| {
            false
        })?;
        self.release(session);
        Ok(raw.outcome != Outcome::Exited(0) || is_windows_uname(&raw.stdout))
    }

    /// 把用户给的目录变成绝对根目录：支持 `~`。
    pub fn resolve_root(&self, path: &str) -> Result<RemoteRoot> {
        let path = path.trim();
        let expanded = match path.strip_prefix('~') {
            Some(rest) if rest.is_empty() || rest.starts_with(['/', '\\']) => {
                let windows = self.probe_windows()?;
                let command = if windows {
                    "$HOME"
                } else {
                    "printf %s \"$HOME\""
                };
                let home = self.run_internal(windows, command, QUICK)?;
                if !home.succeeded() || home.stdout.trim().is_empty() {
                    bail!("Cannot determine the remote home directory");
                }
                format!("{}{rest}", home.stdout.trim())
            }
            _ => path.to_string(),
        };
        RemoteRoot::new(&expanded)
    }

    /// 跑我们自己的脚本（PowerShell / `/bin/sh`）。
    pub fn run_internal(
        &self,
        windows: bool,
        script: &str,
        timeout: Duration,
    ) -> Result<ExecResult> {
        self.run_script(
            windows,
            Runner::Internal,
            script,
            timeout,
            &Cancel::default(),
        )
    }

    /// 跑用户的命令（PowerShell / 登录 shell）。超时或取消时结束它的整个进程组。
    pub fn run_login(
        &self,
        windows: bool,
        script: &str,
        timeout: Duration,
        cancel: &Cancel,
    ) -> Result<ExecResult> {
        self.run_script(windows, Runner::Login, script, timeout, cancel)
    }

    /// 脚本经 stdin 传，不受远端命令行长度限制。注意 POSIX 上用户的命令最终是登录 shell 的
    /// 参数，同机其他用户能在进程列表里看到。
    fn run_script(
        &self,
        windows: bool,
        runner: Runner,
        script: &str,
        timeout: Duration,
        cancel: &Cancel,
    ) -> Result<ExecResult> {
        let tag = format!("ccp-{}", uuid::Uuid::new_v4().simple());
        let (command, stdin) = if windows {
            let script = windows_payload(script, &tag);
            (windows_bootstrap(), STANDARD.encode(script).into_bytes())
        } else {
            (
                POSIX_BOOTSTRAP.to_string(),
                posix_payload(script, runner, &tag).into_bytes(),
            )
        };
        let session = self.session()?;
        let mut result = exec(&session, &command, &stdin, timeout, cancel, |stdout| {
            RemoteProcess::parse(stdout, &tag).is_some_and(|process| self.kill(windows, process))
        })?;
        // 中途停下的连接上可能还挂着没结束的通道，不复用
        if matches!(result.outcome, Outcome::Exited(_) | Outcome::Signaled(_)) {
            self.release(session);
        }
        let marker = if !windows && runner == Runner::Login {
            format!("{tag}-run")
        } else {
            tag
        };
        match after_marker(&result.stdout, &marker) {
            Some(output) => result.stdout = output.to_string(),
            // 登录配置里不加条件的 `exec zsh` 之类：命令根本没有执行，不能报成功
            None if matches!(result.outcome, Outcome::Exited(_)) => bail!(
                "The command did not run: the remote shell ended first. Check the login shell's startup files.\n{}",
                result.stderr.trim()
            ),
            None => {}
        }
        Ok(result)
    }

    /// 另开一条通道结束远端进程；确认已结束才返回 true。
    fn kill(&self, windows: bool, process: RemoteProcess) -> bool {
        self.run_internal(windows, &process.kill_script(windows), QUICK)
            .is_ok_and(|result| result.succeeded())
    }

    fn with_sftp<T>(&self, action: impl FnOnce(&ssh2::Sftp) -> Result<T>) -> Result<T> {
        let session = self.session()?;
        let sftp = session
            .sftp()
            .context("SFTP is unavailable on the remote machine")?;
        let result = action(&sftp);
        drop(sftp);
        self.release(session);
        result
    }

    pub fn is_dir(&self, path: &str) -> Result<bool> {
        self.with_sftp(|sftp| {
            Ok(sftp
                .stat(Path::new(&sftp_path(path)))
                .is_ok_and(|s| s.is_dir()))
        })
    }

    pub fn read_bytes(&self, path: &str, max: u64) -> Result<Vec<u8>> {
        self.with_sftp(|sftp| {
            let mut file = sftp
                .open(Path::new(&sftp_path(path)))
                .with_context(|| format!("Cannot open {path}"))?;
            let stat = file.stat().with_context(|| format!("Cannot stat {path}"))?;
            if stat.is_dir() {
                bail!("{path} is a directory");
            }
            if stat.perm.is_some() && !stat.is_file() {
                bail!("{path} is not a regular file");
            }
            let mut bytes = Vec::new();
            if stat.size.unwrap_or(0) <= max {
                // 大小只是对方报的（/proc 下恒为 0），读取本身也要有上限
                file.take(max + 1)
                    .read_to_end(&mut bytes)
                    .with_context(|| format!("Cannot read {path}"))?;
            }
            if stat.size.unwrap_or(0) > max || bytes.len() as u64 > max {
                bail!(
                    "{path} is larger than {} KB; use `search` or `run` to inspect part of it",
                    max / 1024
                );
            }
            Ok(bytes)
        })
    }

    /// 已有文件开头的一段；文件不存在返回 `None`。
    pub fn read_head(&self, path: &str, max: u64) -> Result<Option<Vec<u8>>> {
        self.with_sftp(|sftp| {
            let name = sftp_path(path);
            let Ok(stat) = sftp.stat(Path::new(&name)) else {
                return Ok(None);
            };
            if stat.perm.is_some() && !stat.is_file() {
                bail!("{path} is not a regular file");
            }
            let mut bytes = Vec::new();
            sftp.open(Path::new(&name))
                .with_context(|| format!("Cannot open {path}"))?
                .take(max)
                .read_to_end(&mut bytes)
                .with_context(|| format!("Cannot read {path}"))?;
            Ok(Some(bytes))
        })
    }

    /// 写到同目录临时文件再替换，绝不原地截断：任何一步断线，原文件都保持完整。
    /// 目标是符号链接时写到它指向的文件。
    pub fn write_bytes(&self, windows: bool, path: &str, content: &[u8]) -> Result<()> {
        let pending = self.with_sftp(|sftp| {
            let requested = sftp_path(path);
            let existing = sftp.stat(Path::new(&requested)).ok();
            if existing.as_ref().is_some_and(FileStat::is_dir) {
                bail!("{path} is a directory");
            }
            let target = match &existing {
                Some(_) => sftp
                    .realpath(Path::new(&requested))
                    .map(|real| real.to_string_lossy().into_owned())
                    .unwrap_or(requested),
                None => {
                    create_parents(sftp, &requested)?;
                    requested
                }
            };
            let temp = format!("{target}.ccpanes-{}", uuid::Uuid::new_v4().simple());
            let uploaded = upload(sftp, &temp, content, existing.as_ref());
            if let Err(error) = uploaded {
                let _ = sftp.unlink(Path::new(&temp));
                return Err(error).with_context(|| format!("Cannot write {path}"));
            }
            let flags = ssh2::RenameFlags::OVERWRITE
                | ssh2::RenameFlags::ATOMIC
                | ssh2::RenameFlags::NATIVE;
            let renamed = sftp
                .rename(Path::new(&temp), Path::new(&target), Some(flags))
                .is_ok();
            Ok((!renamed).then_some((temp, target)))
        })?;
        let Some((temp, target)) = pending else {
            return Ok(());
        };
        // SFTP v3 的 rename 不覆盖已有文件（OpenSSH 的行为），改由对方的系统做替换
        let replaced = self
            .run_internal(windows, &replace_script(windows, &temp, &target), QUICK)
            .and_then(|result| {
                if !result.succeeded() {
                    bail!("{}", result.stderr.trim());
                }
                Ok(())
            });
        if replaced.is_err() {
            let _ = self.with_sftp(|sftp| Ok(sftp.unlink(Path::new(&temp))));
        }
        replaced.with_context(|| format!("Cannot replace {path}; the original is unchanged"))
    }

    /// `(名字, 是否目录, 大小)`，目录在前。
    pub fn list_dir(&self, path: &str) -> Result<Vec<(String, bool, u64)>> {
        self.with_sftp(|sftp| {
            let mut entries: Vec<_> = sftp
                .readdir(Path::new(&sftp_path(path)))
                .with_context(|| format!("Cannot list {path}"))?
                .into_iter()
                .filter_map(|(entry, stat)| {
                    let name = entry.file_name()?.to_string_lossy().into_owned();
                    Some((name, stat.is_dir(), stat.size.unwrap_or(0)))
                })
                .collect();
            entries.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
            Ok(entries)
        })
    }
}

fn upload(
    sftp: &ssh2::Sftp,
    temp: &str,
    content: &[u8],
    existing: Option<&FileStat>,
) -> Result<()> {
    let mut file = sftp.create(Path::new(temp))?;
    file.write_all(content)?;
    let created = file.stat().ok();
    file.close()?;
    let Some(existing) = existing else {
        return Ok(());
    };
    let set = |uid, gid, perm| {
        let _ = sftp.setstat(
            Path::new(temp),
            FileStat {
                size: None,
                uid,
                gid,
                perm,
                atime: None,
                mtime: None,
            },
        );
    };
    // 属主 / 属组和可执行位照旧；没有权限改，或 Windows 服务端不支持时忽略
    if created.is_some_and(|new| (new.uid, new.gid) != (existing.uid, existing.gid)) {
        set(existing.uid, existing.gid, None);
    }
    if let Some(perm) = existing.perm {
        set(None, None, Some(perm & 0o7777));
    }
    Ok(())
}

/// 参数是 SFTP 形式的路径（Windows 为 `/D:/dir/file`）。
fn replace_script(windows: bool, temp: &str, target: &str) -> String {
    if !windows {
        return format!("mv -f -- {} {}", posix_quote(temp), posix_quote(target));
    }
    let native = |path: &str| ps_text(&path.trim_start_matches('/').replace('/', "\\"));
    // Replace 保留原文件的权限；网络盘等不支持时退回改名
    format!(
        "$a={};$b={}\n\
try{{[IO.File]::Replace($a,$b,[NullString]::Value)}}catch{{Move-Item -LiteralPath $a -Destination $b -Force -ErrorAction Stop}}",
        native(temp),
        native(target),
    )
}

/// PowerShell 里的任意文本：不用引号转义（弯引号在 PowerShell 里也是引号）。
pub(super) fn ps_text(text: &str) -> String {
    format!(
        "([Text.Encoding]::UTF8.GetString([Convert]::FromBase64String('{}')))",
        STANDARD.encode(text)
    )
}

fn create_parents(sftp: &ssh2::Sftp, path: &str) -> Result<()> {
    let Some((parent, _)) = path.rsplit_once('/') else {
        return Ok(());
    };
    let mut missing = Vec::new();
    let mut current = parent;
    while !current.is_empty() && sftp.stat(Path::new(current)).is_err() {
        missing.push(current);
        match current.rsplit_once('/') {
            Some((up, _)) => current = up,
            None => break,
        }
    }
    for dir in missing.into_iter().rev() {
        sftp.mkdir(Path::new(dir), 0o755)
            .with_context(|| format!("Cannot create {dir}"))?;
    }
    Ok(())
}

/// 整段读完 stdin 再执行：脚本里的命令读到的 stdin 是空的，不会把脚本吃掉。
const POSIX_BOOTSTRAP: &str = "sh -c 's=$(cat); exec </dev/null; eval \"$s\"'";

/// 用登录 shell 执行 `$s`。csh / tcsh 不接受 `-lc`。
pub(super) const POSIX_LOGIN: &str = "case \"${SHELL##*/}\" in \
csh|tcsh) exec \"$SHELL\" -c \"$s\";; *) exec \"${SHELL:-/bin/sh}\" -lc \"$s\";; esac";

/// 先打印一行「标记 pid 进程组」：停止命令要用；标记之前的内容（登录配置打印的欢迎语）不算输出。
fn posix_payload(script: &str, runner: Runner, tag: &str) -> String {
    let header = format!("echo \"{tag} $$ $(ps -o pgid= -p $$ 2>/dev/null)\"");
    match runner {
        // 非登录环境的 PATH 往往不含 rg / git 的安装位置
        Runner::Internal => format!(
            "{header}\nPATH=\"$PATH:/usr/local/bin:/opt/homebrew/bin:$HOME/.local/bin:$HOME/.cargo/bin\"\n{script}"
        ),
        Runner::Login => format!(
            "{header}\ns={}\n{POSIX_LOGIN}",
            posix_quote(&format!("echo {tag}-run\n{script}"))
        ),
    }
}

fn windows_payload(script: &str, tag: &str) -> String {
    format!("[Console]::Out.WriteLine('{tag} '+$PID);[Console]::Out.Flush()\n{script}")
}

/// 标记所在行之后的内容；没有标记返回 `None`。
fn after_marker<'a>(output: &'a str, marker: &str) -> Option<&'a str> {
    let rest = &output[output.find(marker)? + marker.len()..];
    Some(rest.split_once('\n').map_or("", |(_, rest)| rest))
}

fn is_windows_uname(output: &str) -> bool {
    let name = output.trim().to_ascii_uppercase();
    name.is_empty()
        || ["MINGW", "MSYS", "CYGWIN", "WINDOWS"]
            .iter()
            .any(|prefix| name.starts_with(prefix))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RemoteProcess {
    pid: u32,
    group: Option<u32>,
}

impl RemoteProcess {
    fn parse(stdout: &str, tag: &str) -> Option<Self> {
        let rest = &stdout[stdout.find(tag)? + tag.len()..];
        let mut numbers = rest.lines().next()?.split_whitespace();
        Some(Self {
            pid: numbers.next()?.parse().ok().filter(|pid| *pid > 1)?,
            group: numbers
                .next()
                .and_then(|group| group.parse().ok())
                .filter(|group| *group > 1),
        })
    }

    /// 先礼后兵；退出码 0 = 已经没有了。sshd 会给每条命令单独的会话，进程组就是这条命令；
    /// 万一组长是 sshd 自己，只结束命令本身。信号写成 `kill -TERM "$t"`：BusyBox 不认
    /// `-s SIG --`（照样报错返回非零，于是还活着也被当成没有了），dash 不认 `-s SIG -组号`。
    fn kill_script(&self, windows: bool) -> String {
        let pid = self.pid;
        if windows {
            return format!(
                "$null=taskkill /T /F /PID {pid} 2>&1;Start-Sleep -Milliseconds 200\n\
$global:LASTEXITCODE=[int][bool](Get-Process -Id {pid} -EA SilentlyContinue)"
            );
        }
        let target = match self.group {
            Some(group) => format!(
                "case \"$(ps -o comm= -p {group} 2>/dev/null)\" in *sshd*|*dropbear*) t={pid};; *) t=-{group};; esac"
            ),
            None => format!("t={pid}; pkill -TERM -P {pid} 2>/dev/null"),
        };
        format!(
            "{target}\nkill -TERM \"$t\" 2>/dev/null\ni=0\n\
while kill -0 \"$t\" 2>/dev/null; do\n\
i=$((i+1)); [ $i -eq 20 ] && kill -KILL \"$t\" 2>/dev/null; [ $i -ge 30 ] && exit 1\n\
sleep 0.1 2>/dev/null || sleep 1\ndone\nexit 0"
        )
    }
}

/// 同样经 stdin 收脚本（Base64 的 UTF-8，不受控制台代码页影响）。
fn windows_bootstrap() -> String {
    let script = "$ProgressPreference='SilentlyContinue';\
$u=New-Object Text.UTF8Encoding $false;[Console]::OutputEncoding=$u;$OutputEncoding=$u;\
$s=$u.GetString([Convert]::FromBase64String([Console]::In.ReadToEnd()));\
$global:LASTEXITCODE=0;\
try{& ([scriptblock]::Create($s)) 2>&1|ForEach-Object{\
if($_ -is [Management.Automation.ErrorRecord]){\
if($_.FullyQualifiedErrorId -like 'NativeCommandError*'){[Console]::Error.WriteLine($_.Exception.Message)}\
else{$global:ccpFailed=$true;[Console]::Error.WriteLine(($_|Out-String).TrimEnd())}}else{$_}}|Out-String -Stream -Width 4096}\
catch{[Console]::Error.WriteLine(($_|Out-String).TrimEnd());exit 1};\
if($LASTEXITCODE){exit $LASTEXITCODE};if($global:ccpFailed){exit 1};exit 0";
    let utf16: Vec<u8> = script.encode_utf16().flat_map(u16::to_le_bytes).collect();
    format!(
        "powershell -NoProfile -NonInteractive -ExecutionPolicy Bypass -OutputFormat Text -EncodedCommand {}",
        STANDARD.encode(utf16)
    )
}

/// 边写 stdin 边读两路输出，直到结束、超时或取消。后两种先用 `stop`（参数是目前的 stdout）
/// 结束远端进程，再收一小段尾巴。
fn exec(
    session: &Session,
    command: &str,
    stdin: &[u8],
    timeout: Duration,
    cancel: &Cancel,
    stop: impl Fn(&str) -> bool,
) -> Result<ExecResult> {
    session.set_blocking(true);
    let mut channel = session
        .channel_session()
        .context("Cannot open an SSH channel")?;
    channel
        .exec(command)
        .context("Cannot start the remote command")?;
    session.set_blocking(false);
    let mut deadline = Instant::now() + timeout;
    let mut ending: Option<Outcome> = None;
    let (mut stdout, mut stderr) = (Capture::default(), Capture::default());
    let mut pending = stdin;
    let mut eof_sent = false;
    let mut last_keepalive = Instant::now();
    loop {
        let mut progressed = false;
        if !pending.is_empty() {
            match channel.write(pending) {
                Ok(count) => {
                    pending = &pending[count..];
                    progressed |= count > 0;
                }
                Err(error) if error.kind() == ErrorKind::WouldBlock => {}
                Err(error) => return Err(error).context("Remote command closed its input"),
            }
        } else if !eof_sent {
            match channel.send_eof() {
                Ok(()) => eof_sent = true,
                Err(error) if would_block(&error) => {}
                Err(error) => return Err(error).context("Cannot finish the remote command input"),
            }
        }
        progressed |= stdout.pump(&mut channel.stream(0))?;
        progressed |= stderr.pump(&mut channel.stream(1))?;
        if channel.eof() && !progressed {
            break;
        }
        let expired = Instant::now() >= deadline;
        if ending.is_some() {
            if expired {
                break;
            }
        } else if expired || cancel.is_cancelled() {
            let stopped = stop(&stdout.text());
            ending = Some(if cancel.is_cancelled() {
                Outcome::Cancelled { stopped }
            } else {
                Outcome::TimedOut { stopped }
            });
            deadline = Instant::now() + DRAIN;
        }
        if last_keepalive.elapsed() > Duration::from_secs(15) {
            session.set_keepalive(true, 15);
            let _ = session.keepalive_send();
            last_keepalive = Instant::now();
        }
        if !progressed {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    let outcome = match ending {
        Some(outcome) => outcome,
        None => {
            session.set_blocking(true);
            exit_outcome(&mut channel)?
        }
    };
    Ok(ExecResult {
        outcome,
        stdout: stdout.text(),
        stderr: stderr.text(),
    })
}

/// 被信号终止的命令没有退出码，此时 `exit_status` 是 0，必须先看信号。
fn exit_outcome(channel: &mut Channel) -> Result<Outcome> {
    channel.close().context("Lost the SSH connection")?;
    channel.wait_close().context("Lost the SSH connection")?;
    if let Some(signal) = channel.exit_signal()?.exit_signal {
        return Ok(Outcome::Signaled(signal));
    }
    Ok(Outcome::Exited(channel.exit_status()?))
}

fn would_block(error: &ssh2::Error) -> bool {
    matches!(error.code(), ssh2::ErrorCode::Session(-37))
}

/// 有上限的输出缓冲：保留开头和结尾。
#[derive(Default)]
struct Capture {
    head: Vec<u8>,
    tail: std::collections::VecDeque<u8>,
    dropped: usize,
}

impl Capture {
    fn pump(&mut self, reader: &mut impl Read) -> Result<bool> {
        let mut buffer = [0u8; 16 * 1024];
        match reader.read(&mut buffer) {
            Ok(0) => Ok(false),
            Ok(count) => {
                self.push(&buffer[..count]);
                Ok(true)
            }
            Err(error) if error.kind() == ErrorKind::WouldBlock => Ok(false),
            Err(error) => Err(error).context("Lost the SSH connection"),
        }
    }

    fn push(&mut self, mut bytes: &[u8]) {
        let room = KEEP.saturating_sub(self.head.len()).min(bytes.len());
        self.head.extend_from_slice(&bytes[..room]);
        bytes = &bytes[room..];
        self.tail.extend(bytes);
        let extra = self.tail.len().saturating_sub(KEEP);
        self.tail.drain(..extra);
        self.dropped += extra;
    }

    fn text(&self) -> String {
        let tail: Vec<u8> = self.tail.iter().copied().collect();
        if self.dropped == 0 {
            // 头尾相接处可能切在一个字符中间，先拼字节再解码
            return String::from_utf8_lossy(&[self.head.as_slice(), &tail].concat()).into_owned();
        }
        format!(
            "{}\n[... {} bytes omitted ...]\n{}",
            String::from_utf8_lossy(&self.head),
            self.dropped,
            String::from_utf8_lossy(&tail)
        )
    }
}

#[cfg(test)]
#[path = "shell_tests.rs"]
mod tests;
