//! SSH 连接路由桥接：每主机 SOCKS5 / HTTP 代理隧道与跳板机中继。
//!
//! 内嵌终端直接用 `ssh2` 建连，不经过系统 `ssh`，因此 `-J` 与
//! `ProxyCommand` 都用不上，代理和跳板必须在 Rust 侧自己实现：
//!
//! - **代理**：与代理完成 SOCKS5 / HTTP CONNECT 协商后，这条 TCP 连接
//!   本身就是通往目标的隧道，可直接交给 `Session::set_tcp_stream`，
//!   不需要任何中继线程。
//! - **跳板**：`Session::set_tcp_stream` 只接受裸 OS socket
//!   (`AsRawFd` / `AsRawSocket`)，而 SSH channel 的 `Stream` 不是，
//!   所以需要一对回环 socket 加一个中继线程在两端之间搬字节。
//!
//! 中继线程必须单线程轮询：`ssh2::Stream` 的每次读写都会持有 session
//! 互斥锁，两个阻塞线程对搬会互相等锁而死锁。
//!
//! 凭据安全：代理密码只以 `&str` 在调用栈内传递，绝不写进日志、错误
//! 信息或任何持久化结构；HTTP Basic 的 base64 结果等价于明文，同样
//! 不得出现在任何诊断输出里。

use anyhow::{bail, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use ssh2::Session;
use std::io::{Read, Write};
use std::net::{IpAddr, TcpListener, TcpStream};
use std::thread;
use std::time::Duration;

use super::ssh_relay::{pump_bidirectional, ChannelIo};
use crate::models::{SshProxyConfig, SshProxyKind};

/// 与直连路径保持一致的握手超时；协商完成后 socket 交给 ssh2 管理。
pub(crate) const BRIDGE_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const RELAY_SESSION_TIMEOUT_MS: u32 = 15_000;
const MAX_HTTP_RESPONSE_HEADERS: usize = 16 * 1024;

const SOCKS5_VERSION: u8 = 0x05;
const SOCKS5_AUTH_NONE: u8 = 0x00;
const SOCKS5_AUTH_PASSWORD: u8 = 0x02;
const SOCKS5_AUTH_REJECTED: u8 = 0xff;
const SOCKS5_USERPASS_VERSION: u8 = 0x01;
const SOCKS5_CMD_CONNECT: u8 = 0x01;
const SOCKS5_REPLY_SUCCESS: u8 = 0x00;
const SOCKS5_ATYP_IPV4: u8 = 0x01;
const SOCKS5_ATYP_DOMAIN: u8 = 0x03;
const SOCKS5_ATYP_IPV6: u8 = 0x04;

struct JumpRelayResources {
    relay_side: TcpStream,
    jump_session: Session,
    channel: ssh2::Channel,
}

impl Drop for JumpRelayResources {
    fn drop(&mut self) {
        // 切回阻塞模式再关闭：非阻塞下 libssh2 返回 EAGAIN，
        // channel 释放会被忽略从而泄漏远端转发。
        let _ = self.relay_side.shutdown(std::net::Shutdown::Both);
        self.jump_session.set_blocking(true);
        let _ = self.channel.close();
        let _ = self.channel.wait_close();
    }
}

/// 拼 `host:port`，IPv6 字面量加方括号（HTTP CONNECT 的 authority 要求）。
pub(crate) fn format_address(host: &str, port: u16) -> String {
    if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

/// 解析并连上 `host:port`，逐个候选地址尝试直到超时。
pub(crate) fn open_tcp_stream(address: &str) -> Result<TcpStream> {
    use std::net::ToSocketAddrs;

    let host = address
        .rsplit_once(':')
        .map(|(host, _)| host.trim_start_matches('[').trim_end_matches(']'))
        .unwrap_or(address);
    let mut last_error = None;
    for socket in address
        .to_socket_addrs()
        .with_context(|| format!("Failed to resolve {host}"))?
    {
        match TcpStream::connect_timeout(&socket, BRIDGE_CONNECT_TIMEOUT) {
            Ok(stream) => return Ok(stream),
            Err(error) => last_error = Some(error),
        }
    }
    // 带上最后一个系统错误：「No route to host」在 macOS 上常是本地网络权限，与「超时」「拒绝」的处理完全不同。
    match last_error {
        Some(error) => {
            let hint = local_network_hint(&error);
            Err(error).with_context(|| format!("Failed to connect to {address}{hint}"))
        }
        None => anyhow::bail!("Failed to connect to {address}: no addresses resolved"),
    }
}

/// macOS 的「本地网络」隐私权限没给时，连局域网地址报的是 EHOSTUNREACH（65），
/// 而系统自带的 `ssh` / `nc` 不受限，看着像「终端能连、应用连不上」。直接告诉用户去哪开。
fn local_network_hint(error: &std::io::Error) -> &'static str {
    if cfg!(target_os = "macos") && error.raw_os_error() == Some(65) {
        " (on macOS, allow CC-Panes under System Settings > Privacy & Security > Local Network)"
    } else {
        ""
    }
}

/// 经代理打通到 `target_host:target_port` 的 TCP 隧道。
///
/// 返回的 `TcpStream` 已处于「隧道内部」状态，可直接作为 SSH 传输层。
/// `password` 为 keyring 取出的代理密码，配置了用户名时才需要。
pub(crate) fn open_proxy_tunnel(
    proxy: &SshProxyConfig,
    target_host: &str,
    target_port: u16,
    password: Option<&str>,
) -> Result<TcpStream> {
    let address = format_address(&proxy.host, proxy.port);
    let kind = proxy.kind.as_str();
    let mut stream = open_tcp_stream(&address)
        .with_context(|| format!("Failed to connect to {kind} proxy {address}"))?;
    stream.set_read_timeout(Some(BRIDGE_CONNECT_TIMEOUT))?;
    stream.set_write_timeout(Some(BRIDGE_CONNECT_TIMEOUT))?;

    match proxy.kind {
        SshProxyKind::Socks5 => {
            socks5_handshake(&mut stream, proxy, target_host, target_port, password)
        }
        SshProxyKind::Http => {
            http_connect_handshake(&mut stream, proxy, target_host, target_port, password)
        }
    }
    .with_context(|| {
        format!("{kind} proxy {address} failed to tunnel to {target_host}:{target_port}")
    })?;

    // 保留与直连路径相同的 socket 超时设置：ssh2 的阻塞 IO 依赖它兜底，
    // 协议层超时另由 Session::set_timeout 在握手完成后配置。
    Ok(stream)
}

/// 在已认证的跳板会话上开 `direct-tcpip` 转发，返回目标会话该用的本地 socket。
///
/// 中继线程持有跳板会话与 channel 的所有权，因此调用方只需保管返回的
/// `TcpStream`：目标会话关闭 → 回环 socket 收到 EOF → 线程自行退出并
/// 释放跳板资源，不需要额外的生命周期守卫。
pub(crate) fn establish_jump_tunnel(
    jump_session: Session,
    target_host: &str,
    target_port: u16,
) -> Result<TcpStream> {
    jump_session.set_blocking(true);
    let channel = jump_session
        .channel_direct_tcpip(target_host, target_port, None)
        .with_context(|| {
            format!("Failed to open jump-host forward to {target_host}:{target_port}")
        })?;
    let mut stream = ChannelIo::new(&channel);

    let (session_side, relay_side) = create_loopback_pair()?;
    relay_side
        .set_nonblocking(true)
        .context("Failed to switch the jump relay socket to non-blocking mode")?;
    jump_session.set_timeout(RELAY_SESSION_TIMEOUT_MS);
    jump_session.set_blocking(false);

    let resources = JumpRelayResources {
        relay_side,
        jump_session,
        channel,
    };
    if let Err(error) = thread::Builder::new()
        .name("ccpanes-ssh-jump-relay".to_string())
        .spawn(move || {
            let mut resources = resources;
            let outcome = pump_bidirectional(&mut resources.relay_side, &mut stream);
            if let Err(error) = outcome {
                tracing::debug!(%error, "SSH jump-host relay stopped");
            }
        })
    {
        // `resources` is dropped with the rejected closure, invoking its
        // cleanup guard before the error reaches the caller.
        return Err(anyhow::anyhow!(
            "Failed to start SSH jump-host relay thread: {error}"
        ));
    }

    Ok(session_side)
}

/// 建一对已连接的回环 socket：`(交给目标会话的一端, 留给中继线程的一端)`。
fn create_loopback_pair() -> Result<(TcpStream, TcpStream)> {
    let listener =
        TcpListener::bind("127.0.0.1:0").context("Failed to bind a loopback relay socket")?;
    let address = listener
        .local_addr()
        .context("Failed to read the loopback relay address")?;
    // 内核 backlog 会让 connect 在 accept 之前完成，所以同线程顺序调用不会自锁。
    let session_side =
        TcpStream::connect(address).context("Failed to connect the loopback relay socket")?;
    let (relay_side, _) = listener
        .accept()
        .context("Failed to accept the loopback relay connection")?;
    drop(listener);
    Ok((session_side, relay_side))
}

// ---------------------------------------------------------------------------
// SOCKS5
// ---------------------------------------------------------------------------

fn socks5_handshake(
    stream: &mut TcpStream,
    proxy: &SshProxyConfig,
    host: &str,
    port: u16,
    password: Option<&str>,
) -> Result<()> {
    let mut greeting = vec![SOCKS5_VERSION];
    if proxy.requires_credentials() {
        greeting.push(2);
        greeting.extend_from_slice(&[SOCKS5_AUTH_NONE, SOCKS5_AUTH_PASSWORD]);
    } else {
        greeting.push(1);
        greeting.push(SOCKS5_AUTH_NONE);
    }
    stream
        .write_all(&greeting)
        .context("Failed to send the SOCKS5 greeting to the proxy")?;

    let mut chosen = [0_u8; 2];
    stream
        .read_exact(&mut chosen)
        .context("SOCKS5 proxy closed the connection during the greeting")?;
    if chosen[0] != SOCKS5_VERSION {
        bail!("SOCKS5 proxy replied with an unsupported protocol version");
    }
    match chosen[1] {
        SOCKS5_AUTH_NONE => {}
        SOCKS5_AUTH_PASSWORD => socks5_authenticate(
            stream,
            proxy.username.as_deref().unwrap_or_default(),
            password.unwrap_or_default(),
        )?,
        SOCKS5_AUTH_REJECTED => {
            bail!("SOCKS5 proxy rejected every authentication method offered")
        }
        method => {
            bail!("SOCKS5 proxy selected an unsupported authentication method ({method:#04x})")
        }
    }

    let mut request = vec![SOCKS5_VERSION, SOCKS5_CMD_CONNECT, 0x00];
    append_socks5_address(&mut request, host)?;
    request.extend_from_slice(&port.to_be_bytes());
    stream
        .write_all(&request)
        .with_context(|| format!("Failed to send the SOCKS5 connect request for {host}:{port}"))?;

    let mut reply = [0_u8; 4];
    stream.read_exact(&mut reply).with_context(|| {
        format!("SOCKS5 proxy closed the connection while reaching {host}:{port}")
    })?;
    if reply[0] != SOCKS5_VERSION {
        bail!("SOCKS5 proxy replied with an unsupported protocol version");
    }
    if reply[1] != SOCKS5_REPLY_SUCCESS {
        bail!(
            "SOCKS5 proxy refused the connection to {host}:{port} ({})",
            socks5_reply_text(reply[1])
        );
    }

    // 跳过代理回传的绑定地址：长度由地址类型决定，不读干净会污染后续 SSH 流。
    let bound_length = match reply[3] {
        SOCKS5_ATYP_IPV4 => 4_usize,
        SOCKS5_ATYP_IPV6 => 16,
        SOCKS5_ATYP_DOMAIN => {
            let mut length = [0_u8; 1];
            stream
                .read_exact(&mut length)
                .context("SOCKS5 proxy sent a truncated bound-address length")?;
            usize::from(length[0])
        }
        atyp => bail!("SOCKS5 proxy returned an unsupported bound address type ({atyp:#04x})"),
    };
    let mut sink = vec![0_u8; bound_length + 2];
    stream
        .read_exact(&mut sink)
        .context("SOCKS5 proxy sent a truncated bound address")?;
    Ok(())
}

fn socks5_authenticate(stream: &mut TcpStream, username: &str, password: &str) -> Result<()> {
    if username.len() > 255 || password.len() > 255 {
        bail!("SOCKS5 proxy credentials exceed the 255-byte protocol limit");
    }
    let mut request = Vec::with_capacity(username.len() + password.len() + 3);
    request.push(SOCKS5_USERPASS_VERSION);
    request.push(username.len() as u8);
    request.extend_from_slice(username.as_bytes());
    request.push(password.len() as u8);
    request.extend_from_slice(password.as_bytes());
    // 注意：request 含明文口令，任何错误都只能用固定文案，不得带 payload。
    stream
        .write_all(&request)
        .context("Failed to send the SOCKS5 proxy credentials")?;

    let mut reply = [0_u8; 2];
    stream
        .read_exact(&mut reply)
        .context("SOCKS5 proxy closed the connection during authentication")?;
    if reply[0] != SOCKS5_USERPASS_VERSION {
        bail!("SOCKS5 proxy returned a malformed authentication reply");
    }
    if reply[1] != 0x00 {
        bail!("SOCKS5 proxy rejected the stored proxy credentials");
    }
    Ok(())
}

fn append_socks5_address(buffer: &mut Vec<u8>, host: &str) -> Result<()> {
    let trimmed = host.trim_matches(['[', ']']);
    match trimmed.parse::<IpAddr>() {
        Ok(IpAddr::V4(address)) => {
            buffer.push(SOCKS5_ATYP_IPV4);
            buffer.extend_from_slice(&address.octets());
        }
        Ok(IpAddr::V6(address)) => {
            buffer.push(SOCKS5_ATYP_IPV6);
            buffer.extend_from_slice(&address.octets());
        }
        Err(_) => {
            let bytes = trimmed.as_bytes();
            if bytes.len() > 255 {
                bail!("SOCKS5 target hostname exceeds the 255-byte protocol limit");
            }
            buffer.push(SOCKS5_ATYP_DOMAIN);
            buffer.push(bytes.len() as u8);
            buffer.extend_from_slice(bytes);
        }
    }
    Ok(())
}

fn socks5_reply_text(code: u8) -> &'static str {
    match code {
        0x01 => "general SOCKS server failure",
        0x02 => "connection not allowed by ruleset",
        0x03 => "network unreachable",
        0x04 => "host unreachable",
        0x05 => "connection refused",
        0x06 => "TTL expired",
        0x07 => "command not supported",
        0x08 => "address type not supported",
        _ => "unknown SOCKS5 failure",
    }
}

// ---------------------------------------------------------------------------
// HTTP CONNECT
// ---------------------------------------------------------------------------

fn http_connect_handshake(
    stream: &mut TcpStream,
    proxy: &SshProxyConfig,
    host: &str,
    port: u16,
    password: Option<&str>,
) -> Result<()> {
    let authority = format_address(host, port);
    let mut request = format!("CONNECT {authority} HTTP/1.1\r\nHost: {authority}\r\n");
    if proxy.requires_credentials() {
        // base64 只是编码不是加密，token 等价于明文口令，禁止进入任何错误信息。
        let token = STANDARD.encode(format!(
            "{}:{}",
            proxy.username.as_deref().unwrap_or_default(),
            password.unwrap_or_default()
        ));
        request.push_str(&format!("Proxy-Authorization: Basic {token}\r\n"));
    }
    request.push_str("Proxy-Connection: keep-alive\r\n\r\n");

    stream
        .write_all(request.as_bytes())
        .with_context(|| format!("Failed to send the HTTP CONNECT request for {authority}"))?;

    let response = read_http_response(stream)
        .with_context(|| format!("HTTP proxy closed the connection while reaching {authority}"))?;
    let status = parse_http_status(&response)?;
    if !(200..300).contains(&status) {
        bail!("HTTP proxy refused CONNECT to {authority} (status {status})");
    }
    Ok(())
}

/// 逐字节读到头部结束符为止：一次多读就会吞掉隧道里的 SSH 数据。
fn read_http_response(stream: &mut TcpStream) -> Result<Vec<u8>> {
    let mut response = Vec::with_capacity(256);
    let mut byte = [0_u8; 1];
    loop {
        stream.read_exact(&mut byte)?;
        response.push(byte[0]);
        if response.ends_with(b"\r\n\r\n") {
            return Ok(response);
        }
        if response.len() > MAX_HTTP_RESPONSE_HEADERS {
            bail!("HTTP proxy response headers exceeded {MAX_HTTP_RESPONSE_HEADERS} bytes");
        }
    }
}

fn parse_http_status(response: &[u8]) -> Result<u16> {
    let status_line = String::from_utf8_lossy(response)
        .lines()
        .next()
        .unwrap_or_default()
        .trim()
        .to_string();
    let mut parts = status_line.split_whitespace();
    parts
        .next()
        .context("HTTP proxy returned an empty status line")?;
    let code = parts
        .next()
        .context("HTTP proxy returned a status line without a status code")?;
    code.parse::<u16>()
        .with_context(|| format!("HTTP proxy returned a non-numeric status code '{code}'"))
}

#[cfg(test)]
#[path = "ssh_proxy_bridge_tests.rs"]
mod tests;
