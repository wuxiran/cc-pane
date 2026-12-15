//! Desktop-only discovery. mDNS registration and browsing are shared with core.
//! Tailscale is queried only on explicit user discovery.
use std::net::IpAddr;
use std::process::Command;
use std::time::Duration;

pub use cc_panes_core::services::bot_mesh::mdns::{Advertisement, DiscoveredNode, MdnsHub};
use serde::Serialize;
use serde_json::Value;

const TAILSCALE_TIMEOUT: Duration = Duration::from_secs(3);
const MAX_TAILSCALE_PEERS: usize = 64;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscoveryReport {
    pub nodes: Vec<DiscoveredNode>,
    /// `running` / `notInstalled` / `stopped` / `error`。
    pub tailscale: String,
    /// `ok` / `error:<原因>`。
    pub mdns: String,
    /// 本机是否正在广播（Web 访问 + 允许其他设备连接）。
    pub advertising: bool,
}

/// tailnet 里的一个节点（来自 `tailscale status --json` 的 `Peer`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TailnetPeer {
    pub host_name: String,
    pub dns_name: Option<String>,
    pub ips: Vec<IpAddr>,
    pub online: bool,
}

pub fn parse_tailnet_peers(json_text: &str) -> Result<Vec<TailnetPeer>, String> {
    let value: Value = serde_json::from_str(json_text).map_err(|e| e.to_string())?;
    let Some(peers) = value.get("Peer").and_then(Value::as_object) else {
        return Ok(Vec::new());
    };
    let mut out: Vec<TailnetPeer> = peers
        .values()
        .map(|peer| TailnetPeer {
            host_name: peer["HostName"].as_str().unwrap_or_default().to_string(),
            dns_name: peer["DNSName"]
                .as_str()
                .map(|n| n.trim_end_matches('.').to_string())
                .filter(|n| !n.is_empty()),
            ips: peer["TailscaleIPs"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|ip| ip.as_str()?.parse::<IpAddr>().ok())
                .filter(IpAddr::is_ipv4)
                .collect(),
            online: peer["Online"].as_bool().unwrap_or(false),
        })
        .filter(|peer| !peer.ips.is_empty())
        .collect();
    out.sort_by(|a, b| a.host_name.cmp(&b.host_name));
    out.truncate(MAX_TAILSCALE_PEERS);
    Ok(out)
}

/// `tailscale status --json` 的节点列表。Err = 状态字（notInstalled / stopped / error）。
pub fn tailnet_peers() -> Result<Vec<TailnetPeer>, &'static str> {
    let mut command = Command::new(crate::services::tailscale_service::tailscale_binary());
    command
        .args(["status", "--json"])
        .current_dir(std::env::temp_dir());
    let output = match cc_panes_core::utils::output_with_timeout(&mut command, TAILSCALE_TIMEOUT) {
        Ok(output) => output,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Err("notInstalled"),
        Err(_) => return Err("error"),
    };
    let text = String::from_utf8_lossy(&output.stdout);
    let state = serde_json::from_str::<Value>(&text)
        .ok()
        .and_then(|v| v.get("BackendState")?.as_str().map(str::to_string));
    if state.as_deref() != Some("Running") {
        return Err("stopped");
    }
    parse_tailnet_peers(&text).map_err(|_| "error")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_tailnet_peers() {
        let json = r#"{
            "BackendState": "Running",
            "Peer": {
                "nodekey:a": {"HostName": "studio", "DNSName": "studio.tail1.ts.net.", "TailscaleIPs": ["100.64.0.2", "fd7a::2"], "Online": true},
                "nodekey:b": {"HostName": "phone", "TailscaleIPs": [], "Online": true},
                "nodekey:c": {"HostName": "laptop", "TailscaleIPs": ["100.64.0.3"], "Online": false}
            }
        }"#;
        let peers = parse_tailnet_peers(json).unwrap();
        assert_eq!(peers.len(), 2);
        assert_eq!(peers[0].host_name, "laptop");
        assert!(!peers[0].online);
        assert_eq!(peers[1].dns_name.as_deref(), Some("studio.tail1.ts.net"));
        assert_eq!(peers[1].ips, vec!["100.64.0.2".parse::<IpAddr>().unwrap()]);
        assert!(parse_tailnet_peers("{}").unwrap().is_empty());
        assert!(parse_tailnet_peers("nope").is_err());
    }
}
