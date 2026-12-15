//! Native desktop discovery around the shared mesh service.
pub mod discovery;
pub mod routes;
use crate::services::{AcpChatService, BotService, WebAccessLifecycle};
use cc_panes_core::models::MeshAddressSource;
use cc_panes_core::repository::MeshPeerRepository;
pub use cc_panes_core::services::bot_mesh::*;
use cc_panes_core::services::{
    BotMeshService as Mesh, DeviceService, DeviceTokenService, SettingsService,
};
use std::sync::Arc;
use tauri::{AppHandle, Manager};

pub struct BotMeshService {
    mesh: Arc<Mesh>,
    settings: Arc<SettingsService>,
    mdns: discovery::MdnsHub,
    data_dir: std::path::PathBuf,
    web_access: Option<Arc<WebAccessLifecycle>>,
}

impl std::ops::Deref for BotMeshService {
    type Target = Arc<Mesh>;
    fn deref(&self) -> &Self::Target {
        &self.mesh
    }
}

impl BotMeshService {
    pub fn shared(&self) -> Arc<Mesh> {
        self.mesh.clone()
    }

    pub fn new(
        app: AppHandle,
        bots: Arc<BotService>,
        acp: Arc<AcpChatService>,
        devices: Arc<DeviceService>,
        repo: Arc<MeshPeerRepository>,
        tokens: Arc<DeviceTokenService>,
        settings: Arc<SettingsService>,
    ) -> Self {
        Self {
            data_dir: tokens
                .path()
                .parent()
                .expect("device token data directory")
                .to_owned(),
            web_access: app
                .try_state::<Arc<WebAccessLifecycle>>()
                .map(|state| state.inner().clone()),
            mesh: Arc::new(Mesh::new(
                crate::services::bot_service::runtime(&app),
                bots,
                acp,
                peers::PeerDirectory::new(devices, repo),
                tokens,
            )),
            settings,
            mdns: discovery::MdnsHub::default(),
        }
    }
    /// 对齐 mDNS 广播（启动、改 Web 访问设置后调用）。阻塞，放 spawn_blocking。
    pub fn sync_advertisement(&self) {
        self.refresh_advertisement();
    }

    fn refresh_advertisement(&self) -> bool {
        let web = self.settings.get_settings().web_access;
        if !web.enabled || !web.allow_devices {
            self.mdns.stop();
            return false;
        }
        // Follow the running companion's decision, not a setting saved for
        // the next daemon. An older daemon has no meshAdvertising field.
        if let Some(lifecycle) = &self.web_access {
            let Ok(status) = lifecycle.status(&web) else {
                self.mdns.stop();
                return false;
            };
            if let Some(advertising) = status.mesh_advertising {
                self.mdns.stop();
                return advertising;
            }
            if status.bind_host != "0.0.0.0" {
                self.mdns.stop();
                return false;
            }
        }
        let wanted = self
            .instance_id()
            .map(|instance_id| discovery::Advertisement {
                instance_id,
                name: self.device_name(),
                version: env!("CARGO_PKG_VERSION").to_string(),
                port: web.port,
            });
        self.mdns.sync(&self.data_dir, wanted);
        self.mdns.advertising()
    }

    /// 按需发现：mDNS 浏览 + Tailscale 节点探测；标出哪些地址已属于已配对对端、
    /// 哪些只是实例 id 对上的候选（不自动并入，见 [`peers::PeerDirectory::attach_address`]）。
    pub async fn discover(self: &Arc<Self>) -> discovery::DiscoveryReport {
        let this = self.clone();
        let own = self.instance_id();
        let (mdns, tailnet, advertising) = tauri::async_runtime::spawn_blocking(move || {
            let advertising = this.refresh_advertisement();
            (
                this.mdns.browse(own.as_deref()),
                discovery::tailnet_peers(),
                advertising,
            )
        })
        .await
        .unwrap_or((Err("join error".into()), Err("error"), false));
        let mut nodes = Vec::new();
        let mdns_state = match mdns {
            Ok(found) => {
                nodes.extend(found);
                "ok".to_string()
            }
            Err(error) => format!("error:{error}"),
        };
        let tailscale_state = match tailnet {
            Ok(peers) => {
                nodes.extend(self.probe_tailnet(peers).await);
                "running".to_string()
            }
            Err(state) => state.to_string(),
        };
        for node in nodes.iter_mut() {
            if !node.reachable {
                continue;
            }
            for url in &node.addresses {
                match self
                    .peers()
                    .attach_address(node.instance_id.as_deref(), url)
                {
                    peers::AttachOutcome::Known(device_id) => {
                        node.paired_device_id = Some(device_id);
                    }
                    peers::AttachOutcome::Candidate(device_id) => {
                        node.candidate_device_id.get_or_insert(device_id);
                    }
                    peers::AttachOutcome::None => {}
                }
            }
            if node.paired_device_id.is_some() {
                node.candidate_device_id = None;
            }
        }
        discovery::DiscoveryReport {
            nodes,
            tailscale: tailscale_state,
            mdns: mdns_state,
            advertising,
        }
    }

    /// Tailscale 节点不知道对方端口：按「本机 Web 端口 / 默认端口」各试一次 `/api/health`。
    async fn probe_tailnet(
        &self,
        peers: Vec<discovery::TailnetPeer>,
    ) -> Vec<discovery::DiscoveredNode> {
        let mut ports = vec![self.settings.get_settings().web_access.port, 18080];
        ports.dedup();
        let probes = peers.into_iter().map(|peer| {
            let ports = ports.clone();
            async move {
                let mut reachable = Vec::new();
                if peer.online {
                    for ip in &peer.ips {
                        for port in &ports {
                            let url = format!("http://{ip}:{port}");
                            if peers::health_ok(&url).await {
                                reachable.push(url);
                            }
                        }
                    }
                }
                let ok = !reachable.is_empty();
                discovery::DiscoveredNode {
                    source: MeshAddressSource::Tailscale,
                    name: peer.host_name.clone(),
                    instance_id: None,
                    version: None,
                    addresses: if ok {
                        reachable
                    } else {
                        peer.ips
                            .iter()
                            .map(|ip| format!("http://{ip}:{}", ports[0]))
                            .collect()
                    },
                    online: peer.online,
                    reachable: ok,
                    paired_device_id: None,
                    candidate_device_id: None,
                }
            }
        });
        futures_util::future::join_all(probes).await
    }
}
