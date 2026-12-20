//! 远程会话回连本机编排（docs/111「远程会话回连本机编排」）。
//!
//! 本机在 direct 设备上新建会话、且开了 `orchestrator.allowRemoteCallers` 时：签一枚访客
//! 令牌（绑定这次的 launchId），算出设备能连到的本机地址，往请求里加一条
//! `ccpanes-<本机名>` HTTP MCP。对端按 `extraMcpServers` 注入给 CLI。
//!
//! 判定与拼装都是纯函数（见 `remote_caller_tests.rs`）；[`attach`] 只负责把它们串起来。

use std::collections::BTreeMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, ToSocketAddrs, UdpSocket};
use std::path::Path;

use cc_panes_core::models::{CreateSessionRequest, DeviceConnection, ExtraMcpServer};
use cc_panes_core::services::remote_terminal::RemoteSessionRouter;
use cc_panes_core::utils::orchestrator_manifest;
use tracing::{debug, warn};

use crate::services::OrchestratorService;

const MCP_NAME_PREFIX: &str = "ccpanes-";
const MAX_SLUG_LEN: usize = 31;
const FALLBACK_SLUG: &str = "host";
/// 对端已占用的名字（`ccpanes-hub`），slug 撞上时换掉。
const RESERVED_SLUGS: &[&str] = &["hub"];

/// 名字里只留 `[a-z0-9-]`：其余字符换成 `-`，连续的合并，首尾去掉，最长 31 字符；
/// 什么都不剩时用 `host`。
pub(super) fn mcp_slug(raw: &str) -> String {
    let mut slug = String::with_capacity(raw.len());
    for ch in raw.chars().flat_map(char::to_lowercase) {
        if ch.is_ascii_lowercase() || ch.is_ascii_digit() {
            slug.push(ch);
        } else if !slug.ends_with('-') {
            slug.push('-');
        }
    }
    let mut slug: String = slug.trim_matches('-').chars().take(MAX_SLUG_LEN).collect();
    while slug.ends_with('-') {
        slug.pop();
    }
    if slug.is_empty() {
        return FALLBACK_SLUG.to_string();
    }
    if RESERVED_SLUGS.contains(&slug.as_str()) {
        slug.push_str("-host");
    }
    slug
}

/// 主机名取第一段（去掉 `.local` 等域名后缀），取不到时用给人看的机器名。
pub(super) fn mcp_server_name(hostname: Option<&str>, display_name: Option<&str>) -> String {
    let source = hostname
        .and_then(|host| host.split('.').next())
        .map(str::trim)
        .filter(|host| !host.is_empty())
        .or_else(|| display_name.map(str::trim).filter(|name| !name.is_empty()))
        .unwrap_or(FALLBACK_SLUG);
    format!("{MCP_NAME_PREFIX}{}", mcp_slug(source))
}

/// 只对 direct 设备注入；SSH 设备的会话经隧道连回来还没做，这一版跳过。
pub(super) fn should_inject(
    allow_remote_callers: bool,
    connection: Option<&DeviceConnection>,
) -> Result<(), &'static str> {
    if !allow_remote_callers {
        return Err("allowRemoteCallers is off");
    }
    match connection {
        Some(DeviceConnection::Direct { .. }) => Ok(()),
        Some(DeviceConnection::Ssh { .. }) => Err("ssh devices are not supported yet"),
        None => Err("unknown device"),
    }
}

/// 设备地址的主机与端口（IPv6 去掉方括号）。
pub(super) fn device_host_port(base_url: &str) -> Option<(String, u16)> {
    let parsed = url::Url::parse(base_url).ok()?;
    let host = match parsed.host()? {
        url::Host::Domain(domain) => domain.to_string(),
        url::Host::Ipv4(ip) => ip.to_string(),
        url::Host::Ipv6(ip) => ip.to_string(),
    };
    Some((host, parsed.port_or_known_default()?))
}

/// 本机朝 `target` 发包时会用的源地址（UDP connect 只选路由，不发包）。
/// 对端是回环时直接用 127.0.0.1。
pub(super) fn local_ip_toward(target: SocketAddr) -> Option<IpAddr> {
    if target.ip().is_loopback() {
        return Some(IpAddr::V4(Ipv4Addr::LOCALHOST));
    }
    let bind: SocketAddr = if target.is_ipv4() {
        (Ipv4Addr::UNSPECIFIED, 0).into()
    } else {
        (std::net::Ipv6Addr::UNSPECIFIED, 0).into()
    };
    let socket = UdpSocket::bind(bind).ok()?;
    socket.connect(target).ok()?;
    let ip = socket.local_addr().ok()?.ip();
    (!ip.is_unspecified()).then_some(ip)
}

/// 解析设备主机（可能是域名），优先 IPv4：编排只监听 0.0.0.0。
fn resolve_target(host: &str, port: u16) -> Option<SocketAddr> {
    let addrs: Vec<SocketAddr> = (host, port).to_socket_addrs().ok()?.collect();
    addrs
        .iter()
        .find(|addr| addr.is_ipv4())
        .or_else(|| addrs.first())
        .copied()
}

/// 本机地址能否被编排接住：编排只绑 IPv4；当前仍只绑回环（开关改了还没重启）时，
/// 非回环地址连不上。`bind_host` 为 `None` = 本进程不是编排宿主，交给宿主判断。
pub(super) fn check_reachable(bind_host: Option<&str>, ip: IpAddr) -> Result<(), &'static str> {
    if ip.is_ipv6() {
        return Err("the orchestrator listens on IPv4 only");
    }
    if bind_host == Some(cc_panes_core::utils::orchestrator_bind::LOOPBACK_HOST)
        && !ip.is_loopback()
    {
        return Err(
            "the orchestrator is bound to loopback; restart CC-Panes to apply allowRemoteCallers",
        );
    }
    Ok(())
}

/// 令牌放 URL 的 `?token=`、不带请求头：与本机 `ccpanes` 注入同口径（部分 Claude Code 版本
/// 忽略 MCP headers，Issue #7290），且不声明 `remote_headers` 的 CLI / WSL 运行时也能接上。
/// 编排鉴权同样认 query 里的访客令牌；A 的日志与 Debug 会去掉 URL query。
pub(super) fn build_server(name: String, ip: IpAddr, port: u16, token: &str) -> ExtraMcpServer {
    ExtraMcpServer {
        name,
        // SocketAddr 的 Display 会给 IPv6 加方括号。
        url: format!(
            "http://{}/mcp?token={}",
            SocketAddr::new(ip, port),
            urlencoding::encode(token)
        ),
        headers: BTreeMap::new(),
    }
}

/// 回连所需的本机信息。
pub(super) struct RemoteCallerContext<'a> {
    pub orchestrator: &'a OrchestratorService,
    pub data_dir: &'a Path,
    pub allow_remote_callers: bool,
    pub connection: Option<DeviceConnection>,
    /// 设备实际会被访问的地址（direct 设备择优后的 base URL）。
    pub device_base_url: Option<String>,
}

impl<'a> RemoteCallerContext<'a> {
    /// 阻塞：开关打开时 direct 设备的地址择优可能要探测。
    pub fn resolve(
        router: &RemoteSessionRouter,
        orchestrator: &'a OrchestratorService,
        data_dir: &'a Path,
        device_id: &str,
        allow_remote_callers: bool,
    ) -> Self {
        let connection = router
            .devices()
            .get(device_id)
            .map(|device| device.connection);
        let device_base_url = match connection {
            Some(DeviceConnection::Direct { .. }) if allow_remote_callers => router
                .directory()
                .terminal_endpoint(device_id)
                .map(|endpoint| endpoint.base_url)
                .ok(),
            _ => None,
        };
        Self {
            orchestrator,
            data_dir,
            allow_remote_callers,
            connection,
            device_base_url,
        }
    }
}

/// 编排实际监听的端口：本进程是宿主时取状态，否则读 manifest。
fn orchestrator_port(ctx: &RemoteCallerContext<'_>) -> Option<u16> {
    ctx.orchestrator
        .port()
        .or_else(|| orchestrator_manifest::read_active_endpoint(ctx.data_dir).map(|(port, _)| port))
}

fn local_ip_for_device(ctx: &RemoteCallerContext<'_>) -> Result<IpAddr, &'static str> {
    let base_url = ctx
        .device_base_url
        .as_deref()
        .ok_or("device address unknown")?;
    let (host, port) = device_host_port(base_url).ok_or("device address unparsable")?;
    let target = resolve_target(&host, port).ok_or("device host did not resolve")?;
    let ip = local_ip_toward(target).ok_or("no local route to the device")?;
    let bind = ctx.orchestrator.bind_decision().map(|bind| bind.host);
    check_reachable(bind.as_deref(), ip)?;
    Ok(ip)
}

/// 按需给请求加上回连本机编排的 MCP，返回签了令牌的 launchId（创建失败时据此吊销）。
pub(super) fn attach(
    ctx: &RemoteCallerContext<'_>,
    device_id: &str,
    request: &mut CreateSessionRequest,
) -> Option<String> {
    if let Err(reason) = should_inject(ctx.allow_remote_callers, ctx.connection.as_ref()) {
        debug!(
            device_id,
            reason, "[remote-caller] not injecting ccpanes MCP"
        );
        return None;
    }
    let ip = match local_ip_for_device(ctx) {
        Ok(ip) => ip,
        Err(reason) => {
            warn!(
                device_id,
                reason, "[remote-caller] skip ccpanes MCP injection"
            );
            return None;
        }
    };
    let Some(port) = orchestrator_port(ctx) else {
        warn!(
            device_id,
            "[remote-caller] orchestrator port unknown; skip injection"
        );
        return None;
    };
    let launch_id = request
        .launch_id
        .clone()
        .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    let label = super::local_display_name();
    let token = match ctx
        .orchestrator
        .issue_guest_token(device_id, &launch_id, &label)
    {
        Ok(token) => token,
        Err(error) => {
            warn!(device_id, %error, "[remote-caller] failed to issue guest token");
            return None;
        }
    };
    let hostname = sysinfo::System::host_name();
    let name = mcp_server_name(hostname.as_deref(), Some(&label));
    debug!(device_id, %launch_id, %name, %ip, port, "[remote-caller] injecting ccpanes MCP");
    request.launch_id = Some(launch_id.clone());
    request
        .extra_mcp_servers
        .push(build_server(name, ip, port, &token));
    Some(launch_id)
}

/// 创建失败：作废这次签的令牌。
pub(super) fn revoke(orchestrator: &OrchestratorService, launch_id: &str) {
    if let Err(error) = orchestrator.revoke_guest_launch(launch_id) {
        warn!(%launch_id, %error, "[remote-caller] failed to revoke guest token");
    }
}

#[cfg(test)]
#[path = "remote_caller_tests.rs"]
mod tests;
