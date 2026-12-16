//! 从 WSL 内探活 Windows 宿主地址，并缓存探到的结果。

use super::super::TerminalService;
#[cfg(not(windows))]
use anyhow::anyhow;
use anyhow::Result;
use std::collections::HashMap;
#[cfg(windows)]
use tracing::{info, warn};

/// 探活结果缓存 TTL：宿主网络拓扑短期内稳定，5 分钟内复用结果，
/// 避免每次 create_session 都冷跑一次 wsl.exe（daemon 模式下这是 2s 超时的主要推手）。
#[cfg(windows)]
const WSL_HOST_PROBE_CACHE_TTL: std::time::Duration = std::time::Duration::from_secs(300);
#[cfg(windows)]
static WSL_HOST_PROBE_CACHE: std::sync::OnceLock<WslHostProbeCache> = std::sync::OnceLock::new();

/// WSL→Windows 宿主探活结果缓存（进程级）。key 带 port 是因为 orchestrator
/// 端口随宿主 app 重启变化，而 daemon 进程存活期可能跨越宿主重启。
/// 只缓存探活**成功**的结果；失败/回退不缓存，下次仍会重试。
pub(super) struct WslHostProbeCache {
    entries: std::sync::Mutex<HashMap<(String, u16), (String, std::time::Instant)>>,
}

impl WslHostProbeCache {
    pub(super) fn new() -> Self {
        Self {
            entries: std::sync::Mutex::new(HashMap::new()),
        }
    }

    pub(super) fn get_or_probe(
        &self,
        distro: &str,
        port: u16,
        ttl: std::time::Duration,
        probe: impl FnOnce() -> Option<String>,
    ) -> Option<String> {
        let key = (distro.to_string(), port);
        if let Ok(entries) = self.entries.lock() {
            if let Some((host, at)) = entries.get(&key) {
                if at.elapsed() < ttl {
                    return Some(host.clone());
                }
            }
        }
        let host = probe()?;
        if let Ok(mut entries) = self.entries.lock() {
            entries.insert(key, (host.clone(), std::time::Instant::now()));
        }
        Some(host)
    }
}

/// WSL 内跑的探活脚本：收集候选宿主地址，逐个对 orchestrator `/api/health` 发最小 HTTP
/// 请求，命中本 orchestrator 独有的 `{"status":"ok"}` 就 echo 该 host 并退出。
/// `$1` = 端口。全程带 `timeout 1` 逐候选兜底，缺 bash/timeout 则整体失败（调用方回退）。
pub(super) fn wsl_host_probe_script() -> &'static str {
    r#"port="$1"
gw=$(ip route show default 2>/dev/null | awk '/default/ {print $3; exit}')
ns=$(awk '/^nameserver/ {print $2}' /etc/resolv.conf 2>/dev/null)
for h in 127.0.0.1 $gw $ns; do
  [ -n "$h" ] || continue
  resp=$(timeout 1 bash -c "exec 3<>/dev/tcp/$h/$port && printf 'GET /api/health HTTP/1.0\r\nConnection: close\r\n\r\n' >&3 && head -c 256 <&3" 2>/dev/null)
  case "$resp" in *'"status"'*) printf '%s' "$h"; exit 0;; esac
done
exit 1
"#
}

/// 把探活脚本 base64 编码后包进一条 `bash -c` 参数，彻底避开 wsl.exe→bash 的引号地狱。
/// 结果形如 `echo <base64> | base64 -d | bash -s <port>`，只含字母数字/`+//=`/管道/空格。
#[cfg(windows)]
pub(super) fn wsl_host_probe_bash_arg(port: u16) -> String {
    use base64::Engine as _;
    let encoded = base64::engine::general_purpose::STANDARD.encode(wsl_host_probe_script());
    format!("echo {encoded} | base64 -d | bash -s {port}")
}

#[cfg(windows)]
fn probe_reachable_wsl_windows_host(
    wsl_path: &std::path::Path,
    distro: &str,
    port: u16,
) -> Option<String> {
    let arg = wsl_host_probe_bash_arg(port);
    let output = crate::utils::no_window_command(wsl_path)
        .args(["-d", distro, "bash", "-c", &arg])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let host = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if host.is_empty() {
        None
    } else {
        Some(host)
    }
}

impl TerminalService {
    #[cfg(windows)]
    pub(in super::super) fn resolve_reachable_wsl_windows_host(
        &self,
        wsl_path: &std::path::Path,
        distro: &str,
        port: u16,
    ) -> Result<String> {
        // 从 **WSL 内部** 探活候选宿主地址，选第一个能连到 orchestrator `/api/health` 的：
        //   1. 127.0.0.1 —— mirrored 网络下 WSL 回环直达宿主
        //   2. 默认网关（`ip route show default`）—— NAT 下即 Windows 宿主的 vEthernet(WSL) IP
        //   3. `/etc/resolv.conf` 的 nameserver —— NAT 下通常也是宿主 IP
        // 必须从 WSL 侧探（而非 Windows 侧），才能真正区分 mirrored / NAT。
        // 探不到（无 bash/timeout 等）则回退 127.0.0.1，保持 mirrored 旧行为、NAT 不更坏。
        // 成功结果按 (distro, port) 缓存 5 分钟，回退值不缓存。
        let cached = WSL_HOST_PROBE_CACHE
            .get_or_init(WslHostProbeCache::new)
            .get_or_probe(distro, port, WSL_HOST_PROBE_CACHE_TTL, || {
                probe_reachable_wsl_windows_host(wsl_path, distro, port)
            });
        match cached {
            Some(host) => {
                info!(distro = %distro, port = %port, host = %host, "resolved reachable WSL→Windows host for MCP");
                Ok(host)
            }
            None => {
                warn!(
                    distro = %distro,
                    port = %port,
                    "could not probe a reachable WSL→Windows host; falling back to 127.0.0.1 (works only under mirrored networking)"
                );
                Ok("127.0.0.1".to_string())
            }
        }
    }

    #[cfg(not(windows))]
    pub(in super::super) fn resolve_reachable_wsl_windows_host(
        &self,
        _wsl_path: &std::path::Path,
        _distro: &str,
        _port: u16,
    ) -> Result<String> {
        Err(anyhow!("WSL launch is only supported on Windows"))
    }
}
