//! 一台 SSH 机器上的命令执行与 SFTP。连接空闲时复用；并发调用各用一条，长命令不挡住读文件。

use std::io::{ErrorKind, Read, Write};
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use ssh2::{Channel, FileStat, Session};

use super::paths::{sftp_path, RemoteRoot};
use crate::models::SshMachine;
use crate::services::SshConnectionService;

const QUICK: Duration = Duration::from_secs(30);
const MAX_IDLE: usize = 3;
/// 每个输出流保留的上限；超出部分丢掉中间，头尾都留。
const KEEP: usize = 24 * 1024;

#[derive(Debug, Default)]
pub struct ExecResult {
    /// `None` = 超时，命令可能还在远端运行。
    pub status: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

pub struct RemoteShell {
    connection: Arc<SshConnectionService>,
    machine: SshMachine,
    idle: Mutex<Vec<Session>>,
    windows: OnceLock<bool>,
}

impl RemoteShell {
    pub fn new(connection: Arc<SshConnectionService>, machine: SshMachine) -> Self {
        Self {
            connection,
            machine,
            idle: Mutex::new(Vec::new()),
            windows: OnceLock::new(),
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

    pub fn is_windows(&self) -> Result<bool> {
        if let Some(windows) = self.windows.get() {
            return Ok(*windows);
        }
        let session = self.session()?;
        // Windows 没有 uname：cmd 与 PowerShell 都会失败
        let probe = exec(&session, "uname -s", b"", QUICK)?;
        self.release(session);
        let windows = probe.status != Some(0) || probe.stdout.trim().is_empty();
        Ok(*self.windows.get_or_init(|| windows))
    }

    /// 把用户给的目录变成绝对根目录：支持 `~`。
    pub fn resolve_root(&self, path: &str) -> Result<RemoteRoot> {
        let path = path.trim();
        let expanded = match path.strip_prefix('~') {
            Some(rest) if rest.is_empty() || rest.starts_with(['/', '\\']) => {
                let command = if self.is_windows()? {
                    "$HOME"
                } else {
                    "printf %s \"$HOME\""
                };
                let home = self.run_script(command, QUICK)?;
                if home.status != Some(0) || home.stdout.trim().is_empty() {
                    bail!("Cannot determine the remote home directory");
                }
                format!("{}{rest}", home.stdout.trim())
            }
            _ => path.to_string(),
        };
        RemoteRoot::new(&expanded)
    }

    /// 在远端 shell（PowerShell / 登录 shell）里跑一段脚本。脚本经 stdin 传，不受命令行长度
    /// 限制，也不出现在远端进程列表里。
    pub fn run_script(&self, script: &str, timeout: Duration) -> Result<ExecResult> {
        let (command, stdin) = if self.is_windows()? {
            (windows_bootstrap(), STANDARD.encode(script).into_bytes())
        } else {
            (POSIX_BOOTSTRAP.to_string(), script.as_bytes().to_vec())
        };
        let session = self.session()?;
        let result = exec(&session, &command, &stdin, timeout)?;
        // 超时的连接上还挂着没结束的通道，不复用
        if result.status.is_some() {
            self.release(session);
        }
        Ok(result)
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
            if stat.size.unwrap_or(0) > max {
                bail!(
                    "{path} is larger than {} KB; use `search` or `run` to inspect part of it",
                    max / 1024
                );
            }
            let mut bytes = Vec::new();
            file.read_to_end(&mut bytes)
                .with_context(|| format!("Cannot read {path}"))?;
            Ok(bytes)
        })
    }

    /// 写到同目录临时文件再改名：断线时原文件保持完整。目标是符号链接时写到它指向的文件。
    pub fn write_bytes(&self, path: &str, content: &[u8]) -> Result<()> {
        self.with_sftp(|sftp| {
            let requested = sftp_path(path);
            let existing = sftp.stat(Path::new(&requested)).ok();
            if existing.as_ref().is_some_and(FileStat::is_dir) {
                bail!("{path} is a directory");
            }
            let target = match existing {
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
            let written = (|| -> Result<()> {
                let mut file = sftp.create(Path::new(&temp))?;
                file.write_all(content)?;
                drop(file);
                if let Some(perm) = existing.as_ref().and_then(|stat| stat.perm) {
                    // 保留可执行位；Windows 服务端不支持，忽略
                    let _ = sftp.setstat(
                        Path::new(&temp),
                        FileStat {
                            size: None,
                            uid: None,
                            gid: None,
                            perm: Some(perm & 0o7777),
                            atime: None,
                            mtime: None,
                        },
                    );
                }
                let flags = ssh2::RenameFlags::OVERWRITE
                    | ssh2::RenameFlags::ATOMIC
                    | ssh2::RenameFlags::NATIVE;
                if sftp
                    .rename(Path::new(&temp), Path::new(&target), Some(flags))
                    .is_ok()
                {
                    return Ok(());
                }
                // SFTP v3 的 rename 不覆盖已有文件（OpenSSH 的行为）：退回原地写入，内容先行完整上传过
                let mut file = sftp.create(Path::new(&target))?;
                file.write_all(content)?;
                Ok(())
            })();
            let _ = sftp.unlink(Path::new(&temp));
            written.with_context(|| format!("Cannot write {path}"))
        })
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

/// 整段读完 stdin 再交给登录 shell：脚本里的命令读到的 stdin 是空的，不会把脚本吃掉。
const POSIX_BOOTSTRAP: &str = "sh -c 's=$(cat); exec \"${SHELL:-/bin/sh}\" -lc \"$s\" </dev/null'";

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

/// 边写 stdin 边读两路输出，直到结束或超时。
fn exec(session: &Session, command: &str, stdin: &[u8], timeout: Duration) -> Result<ExecResult> {
    session.set_blocking(true);
    let mut channel = session
        .channel_session()
        .context("Cannot open an SSH channel")?;
    channel
        .exec(command)
        .context("Cannot start the remote command")?;
    session.set_blocking(false);
    let deadline = Instant::now() + timeout;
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
        if Instant::now() >= deadline {
            return Ok(ExecResult {
                status: None,
                stdout: stdout.text(),
                stderr: stderr.text(),
            });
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
    session.set_blocking(true);
    let status = exit_status(&mut channel)?;
    Ok(ExecResult {
        status: Some(status),
        stdout: stdout.text(),
        stderr: stderr.text(),
    })
}

fn exit_status(channel: &mut Channel) -> Result<i32> {
    channel.close().context("Lost the SSH connection")?;
    channel.wait_close().context("Lost the SSH connection")?;
    channel
        .exit_status()
        .context("The remote command did not report an exit code")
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
