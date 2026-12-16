//! Shared mDNS responder and on-demand browser. Only the desktop calls browse.
//! Holding the owner file through withdrawal prevents simultaneous registrations
//! by a desktop fallback and its background Web companion.
use std::{collections::HashMap, fs::File, path::Path, sync::Mutex, time::Duration};

use mdns_sd::{ServiceDaemon, ServiceEvent, ServiceInfo};
use serde::Serialize;
use tracing::{debug, info, warn};

use crate::models::{settings::WebAccessSettings, MeshAddressSource};
use crate::services::{web_companion::WebAccessStatus, DeviceTokenService};
use crate::utils::file_lock::FileLock;

pub const SERVICE_TYPE: &str = "_ccpanes._tcp.local.";
const BROWSE_WINDOW: Duration = Duration::from_millis(2200);

/// 本机广播的内容。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Advertisement {
    pub instance_id: String,
    pub name: String,
    pub version: String,
    pub port: u16,
}

/// 发现到的一个 CC-Panes 节点。
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DiscoveredNode {
    pub source: MeshAddressSource,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub instance_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// 可尝试的地址（`http://ip:port`）。
    pub addresses: Vec<String>,
    /// Tailscale 节点是否在线（mDNS 结果恒 true）。
    pub online: bool,
    /// `/api/health` 是否通（Tailscale 节点探测端口后填）。
    pub reachable: bool,
    /// 这个地址已经是某个已配对设备的候选（手填 / 配对 / 用户确认过）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub paired_device_id: Option<String>,
    /// 实例 id 对上了某个已配对设备、但地址是新的：等用户在「其他电脑」里确认
    /// 后才记为它的地址（mDNS / Tailscale 广播可伪造，绝不自动并入）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub candidate_device_id: Option<String>,
}

#[derive(Default)]
pub struct MdnsHub {
    inner: Mutex<MdnsState>,
}

#[derive(Default)]
struct MdnsState {
    daemon: Option<ServiceDaemon>,
    advertised: Option<(Advertisement, Registration, FileLock)>,
    browsers: usize,
}

/// 一次生效中的广播。
enum Registration {
    /// mdns-sd 自带 responder（值 = 服务全名，注销用）。
    Mdns(String),
    /// macOS：系统 mDNSResponder（drop 即注销）。见 [`super::bonjour`]。
    #[cfg(target_os = "macos")]
    Bonjour(super::bonjour::Registration),
}

fn instance_label(ad: &Advertisement) -> String {
    format!(
        "{}-{}",
        ad.name,
        ad.instance_id.chars().take(6).collect::<String>()
    )
}

fn txt(ad: &Advertisement) -> HashMap<String, String> {
    HashMap::from([
        ("instanceId".to_string(), ad.instance_id.clone()),
        ("name".to_string(), ad.name.clone()),
        ("version".to_string(), ad.version.clone()),
        ("port".to_string(), ad.port.to_string()),
    ])
}

/// mDNS 主机名：只留字母数字和 `-`。
fn host_label(name: &str, instance_id: &str) -> String {
    let mut label: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    label = label.trim_matches('-').to_string();
    if label.is_empty() {
        label = format!(
            "ccpanes-{}",
            instance_id.chars().take(8).collect::<String>()
        );
    }
    format!("{label}.local.")
}

fn claim(data_dir: &Path) -> Option<FileLock> {
    let owner = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(data_dir.join("mesh-discovery.lock"))
        .ok()?;
    FileLock::try_acquire(owner).ok()
}

impl MdnsState {
    fn withdraw(&mut self) {
        if let Some((_, registration, _owner)) = self.advertised.take() {
            match registration {
                Registration::Mdns(fullname) => {
                    if let Some(daemon) = self.daemon.as_ref() {
                        let _ = daemon.unregister(&fullname);
                    }
                }
                #[cfg(target_os = "macos")]
                Registration::Bonjour(registration) => drop(registration),
            }
            info!("bot mesh: mDNS advertisement withdrawn");
        }
    }

    fn daemon(&mut self) -> Result<&ServiceDaemon, String> {
        if self.daemon.is_none() {
            self.daemon = Some(ServiceDaemon::new().map_err(|error| error.to_string())?);
        }
        Ok(self.daemon.as_ref().expect("daemon just created"))
    }

    /// 既不（经 mdns-sd）广播也不浏览时关掉守护线程。
    fn release_if_idle(&mut self) {
        if self.browsers == 0 && !matches!(self.advertised, Some((_, Registration::Mdns(_), _))) {
            if let Some(daemon) = self.daemon.take() {
                let _ = daemon.shutdown();
            }
        }
    }
}

// The daemon and core crate versions do not identify the desktop release.
fn app_version() -> String {
    option_env!("CC_PANES_APP_VERSION")
        .map(str::to_owned)
        .unwrap_or_else(|| {
            serde_json::from_str::<serde_json::Value>(include_str!("../../../../package.json"))
                .ok()
                .and_then(|value| value["version"].as_str().map(str::to_owned))
                .unwrap_or_default()
        })
}

fn public_device_listener(web: &WebAccessSettings, status: &WebAccessStatus) -> bool {
    web.enabled
        && web.allow_devices
        && status.enabled
        && status.running
        && status.pid.is_some()
        && status.bind_host == "0.0.0.0"
        && status.port != 0
        && status.port == web.port
}

impl MdnsHub {
    /// Called only by the daemon owning the Web companion. A false report
    /// still delegates ownership to the daemon, preventing desktop fallback
    /// from advertising a stopped or loopback-only service.
    pub fn sync_background(
        &self,
        data_dir: &Path,
        enabled: bool,
        web: &WebAccessSettings,
        status: &WebAccessStatus,
    ) -> Option<bool> {
        if !enabled || !public_device_listener(web, status) {
            self.stop();
            return enabled.then_some(false);
        }
        if self
            .lock()
            .advertised
            .as_ref()
            .is_some_and(|(ad, _, _)| ad.port == status.port)
        {
            return Some(true);
        }
        let wanted = DeviceTokenService::in_data_dir(data_dir)
            .instance_id()
            .map(|instance_id| Advertisement {
                instance_id,
                name: sysinfo::System::host_name().unwrap_or_else(|| "cc-panes-desktop".to_owned()),
                version: app_version(),
                port: status.port,
            });
        self.sync(data_dir, wanted);
        Some(self.advertising())
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, MdnsState> {
        self.inner.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub fn advertising(&self) -> bool {
        self.lock().advertised.is_some()
    }

    pub fn stop(&self) {
        let mut state = self.lock();
        state.withdraw();
        state.release_if_idle();
    }

    /// 把广播状态对齐到期望值（None = 不广播）。幂等。
    pub fn sync(&self, data_dir: &Path, wanted: Option<Advertisement>) {
        let mut state = self.lock();
        if state.advertised.as_ref().map(|(ad, _, _)| ad) == wanted.as_ref() {
            return;
        }
        state.withdraw();
        let Some(ad) = wanted else {
            state.release_if_idle();
            return;
        };
        // 空闲桌面、随附 Web 和换代中的 daemon 共用同一数据目录的广播权。
        // 注册失败不留锁，下一次 Web 巡检可以重新尝试。
        let Some(owner) = claim(data_dir) else {
            state.release_if_idle();
            return;
        };
        // macOS 优先走系统 mDNSResponder：mdns-sd 自己发的多播在物理网卡上会被
        // 「本地网络」隐私闸门拦成 EHOSTUNREACH，只剩 lo0/127.0.0.1 能被看到。
        #[cfg(target_os = "macos")]
        {
            let service_type = SERVICE_TYPE.trim_end_matches(".local.");
            match super::bonjour::register(&instance_label(&ad), service_type, ad.port, &txt(&ad)) {
                Ok(registration) => {
                    info!(
                        port = ad.port,
                        "bot mesh: advertising _ccpanes._tcp via Bonjour"
                    );
                    state.advertised = Some((ad, Registration::Bonjour(registration), owner));
                    return;
                }
                Err(error) => {
                    warn!(error = %error, "bot mesh: Bonjour registration failed, falling back to mdns-sd");
                }
            }
        }
        let info = ServiceInfo::new(
            SERVICE_TYPE,
            &instance_label(&ad),
            &host_label(&ad.name, &ad.instance_id),
            "",
            ad.port,
            txt(&ad),
        )
        .map(ServiceInfo::enable_addr_auto);
        let result = info.map_err(|e| e.to_string()).and_then(|info| {
            let fullname = info.get_fullname().to_string();
            state
                .daemon()?
                .register(info)
                .map_err(|e| e.to_string())
                .map(|()| fullname)
        });
        match result {
            Ok(fullname) => {
                info!(port = ad.port, "bot mesh: advertising _ccpanes._tcp");
                state.advertised = Some((ad, Registration::Mdns(fullname), owner));
            }
            Err(error) => {
                warn!(error = %error, "bot mesh: mDNS advertisement failed");
                state.release_if_idle();
            }
        }
    }

    /// 浏览一个窗口期，收集解析出的节点（阻塞，调用方放 spawn_blocking）。
    pub fn browse(&self, own_instance: Option<&str>) -> Result<Vec<DiscoveredNode>, String> {
        let receiver = {
            let mut state = self.lock();
            let receiver = state
                .daemon()?
                .browse(SERVICE_TYPE)
                .map_err(|e| e.to_string())?;
            state.browsers += 1;
            receiver
        };
        let deadline = std::time::Instant::now() + BROWSE_WINDOW;
        let mut nodes: HashMap<String, DiscoveredNode> = HashMap::new();
        while let Some(left) = deadline.checked_duration_since(std::time::Instant::now()) {
            let Ok(event) = receiver.recv_timeout(left) else {
                break;
            };
            if let ServiceEvent::ServiceResolved(resolved) = event {
                let instance = resolved
                    .get_property_val_str("instanceId")
                    .map(str::to_string);
                if instance.is_some() && instance.as_deref() == own_instance {
                    continue;
                }
                let port = resolved
                    .get_property_val_str("port")
                    .and_then(|p| p.parse().ok())
                    .unwrap_or(resolved.get_port());
                let mut addresses: Vec<String> = resolved
                    .get_addresses()
                    .iter()
                    .map(|ip| ip.to_ip_addr())
                    .filter(|ip| ip.is_ipv4() && !ip.is_loopback())
                    .map(|ip| format!("http://{ip}:{port}"))
                    .collect();
                addresses.sort();
                let key = instance
                    .clone()
                    .unwrap_or_else(|| resolved.get_fullname().to_string());
                let entry = nodes.entry(key).or_insert_with(|| DiscoveredNode {
                    source: MeshAddressSource::Lan,
                    name: resolved
                        .get_property_val_str("name")
                        .unwrap_or(resolved.get_hostname())
                        .to_string(),
                    instance_id: instance.clone(),
                    version: resolved.get_property_val_str("version").map(str::to_string),
                    addresses: Vec::new(),
                    online: true,
                    reachable: true,
                    paired_device_id: None,
                    candidate_device_id: None,
                });
                for address in addresses {
                    if !entry.addresses.contains(&address) {
                        entry.addresses.push(address);
                    }
                }
            }
        }
        let mut state = self.lock();
        state.browsers -= 1;
        if state.browsers == 0 {
            if let Some(daemon) = state.daemon.as_ref() {
                let _ = daemon.stop_browse(SERVICE_TYPE);
            }
        }
        state.release_if_idle();
        debug!(count = nodes.len(), "bot mesh: mDNS browse finished");
        Ok(nodes.into_values().collect())
    }
}

impl Drop for MdnsHub {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // A dormant WebChild and an in-memory registration keep tests off the
    // network. No service daemon, keyring or actual Web process is used.
    fn listener() -> (WebAccessSettings, WebAccessStatus) {
        let web = WebAccessSettings {
            enabled: true,
            allow_devices: true,
            ..Default::default()
        };
        let mut status = crate::services::web_companion::WebChild::default().status(&web);
        status.running = true;
        status.pid = Some(42);
        (web, status)
    }

    #[test]
    fn only_the_active_device_listener_is_eligible() {
        let (mut web, mut status) = listener();
        assert!(public_device_listener(&web, &status));
        web.allow_devices = false;
        web.allow_lan = true;
        assert!(!public_device_listener(&web, &status));
        web.allow_devices = true;
        web.enabled = false;
        assert!(!public_device_listener(&web, &status));
        web.enabled = true;
        status.enabled = false;
        assert!(!public_device_listener(&web, &status));
        status.enabled = true;
        status.running = false;
        assert!(!public_device_listener(&web, &status));
        status.running = true;
        status.pid = None;
        assert!(!public_device_listener(&web, &status));
        status.pid = Some(42);
        status.port = 1;
        assert!(!public_device_listener(&web, &status));
        status.port = web.port;
        status.bind_host = "127.0.0.1".into();
        assert!(!public_device_listener(&web, &status));
    }

    #[test]
    fn disabled_discovery_does_not_touch_identity_or_announce_ownership() {
        let dir = tempfile::tempdir().unwrap();
        let (web, mut status) = listener();
        let hub = MdnsHub::default();
        assert_eq!(hub.sync_background(dir.path(), false, &web, &status), None);
        assert!(dir.path().read_dir().unwrap().next().is_none());

        let legacy = serde_json::to_value(&status).unwrap();
        assert!(legacy.get("meshAdvertising").is_none());
        let old: WebAccessStatus = serde_json::from_value(legacy).unwrap();
        assert_eq!(old.mesh_advertising, None);
        status.running = false;
        status.mesh_advertising = hub.sync_background(dir.path(), true, &web, &status);
        assert_eq!(
            serde_json::to_value(&status).unwrap()["meshAdvertising"],
            false
        );
        assert!(dir.path().read_dir().unwrap().next().is_none());
    }

    #[test]
    fn same_listener_keeps_registration_and_device_revocation_withdraws_it() {
        let dir = tempfile::tempdir().unwrap();
        let (mut web, status) = listener();
        let hub = MdnsHub::default();
        let ad = Advertisement {
            instance_id: "fixture".into(),
            name: "fixture".into(),
            version: "test".into(),
            port: status.port,
        };
        hub.lock().advertised = Some((
            ad,
            Registration::Mdns("fixture".into()),
            claim(dir.path()).unwrap(),
        ));
        assert_eq!(
            hub.sync_background(dir.path(), true, &web, &status),
            Some(true)
        );
        assert!(claim(dir.path()).is_none());
        web.allow_devices = false;
        assert_eq!(
            hub.sync_background(dir.path(), true, &web, &status),
            Some(false)
        );
        assert!(!hub.advertising());
        assert!(claim(dir.path()).is_some());
    }

    #[test]
    fn one_advertiser_per_data_directory_until_release() {
        let dir = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let old = claim(dir.path()).unwrap();
        assert!(claim(dir.path()).is_none());
        assert!(claim(other.path()).is_some());
        drop(old);
        assert!(claim(dir.path()).is_some());
    }

    #[test]
    fn host_labels_are_dns_safe() {
        assert_eq!(host_label("Wu's Mac", "abc"), "Wu-s-Mac.local.");
        assert_eq!(
            host_label("吴的电脑", "abcdef123"),
            "ccpanes-abcdef12.local."
        );
    }
}
