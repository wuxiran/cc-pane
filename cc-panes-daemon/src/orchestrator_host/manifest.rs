//! 宿主 manifest 与身份（docs/123 §3.2 第 5 条、§3.5）。
//!
//! - 会话 token 一律从现有 manifest 读回（`read_endpoint`，`stopped` 的也算），只有
//!   manifest 不存在时才生成：已在运行的 CLI 会话把 token 写死了，换宿主不能换 token。
//! - 桥 token 每次取得宿主身份时新生成。
//! - manifest 的形状与桌面 `start()` 写的逐字段相同；`pid` = daemon pid，`startedAt` =
//!   **本次取得宿主身份的时刻**，与编排监听 `/api/health` 报的一致，所以
//!   `health_matches_manifest` 和 ctl 的 `validate_identity` 都不用改。
//! - 发布 / 退役沿用 core 的跨进程文件锁；退役比对 pid / startedAt，保留 token。

use std::path::Path;

use cc_panes_core::utils::{orchestrator_manifest, orchestrator_manifest_lifecycle};
use serde_json::Value;

/// 编排监听的身份：manifest 与 `/api/health` 报同一对值。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HostIdentity {
    pub pid: u32,
    pub started_at: u64,
}

pub const ORCHESTRATOR_SERVICE: &str = "cc-panes-orchestrator";

/// 与桌面 `generate_token` 同强度：16 字节 CSPRNG → 32 位十六进制。
pub fn generate_token() -> String {
    use rand::RngCore;
    let mut bytes = [0_u8; 16];
    rand::rng().fill_bytes(&mut bytes);
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// 会话 token：沿用 manifest 里的（含已退役的），没有才生成。
pub fn session_token(data_dir: &Path) -> String {
    orchestrator_manifest::read_endpoint(data_dir)
        .map(|(_, token)| token)
        .unwrap_or_else(generate_token)
}

/// 与桌面 `start()` 写的 manifest 同形（`lifecycle` 由 `publish` 补上）。
pub fn manifest_value(port: u16, token: &str, bridge_token: &str, identity: HostIdentity) -> Value {
    serde_json::json!({
        "service": ORCHESTRATOR_SERVICE,
        "pid": identity.pid,
        "startedAt": identity.started_at,
        "mcpServers": {
            "ccpanes": {
                "type": "http",
                "url": format!("http://127.0.0.1:{port}/mcp?token={token}"),
                "headers": {
                    "Authorization": format!("Bearer {token}")
                }
            }
        },
        "bridge": { "token": bridge_token }
    })
}

pub fn publish(data_dir: &Path, manifest: Value) -> anyhow::Result<()> {
    orchestrator_manifest_lifecycle::publish(data_dir, manifest)
}

/// 只有 pid / startedAt 都是本任期的才标 `stopped`；token 保留。
pub fn retire(data_dir: &Path, identity: HostIdentity) -> anyhow::Result<bool> {
    orchestrator_manifest_lifecycle::retire(data_dir, identity.pid, identity.started_at)
}

/// 别的进程是不是正在当宿主（§3.4）：manifest 没退役、不是本进程写的、端口上的
/// `/api/health` 与 manifest 身份一致。旧桌面（不认识租约）也会被这样认出来。
pub fn foreign_host_live(
    data_dir: &Path,
    own_pid: u32,
    probe: &dyn Fn(u16, &Path) -> bool,
) -> bool {
    let Ok(content) =
        std::fs::read_to_string(data_dir.join(orchestrator_manifest::ORCHESTRATOR_MANIFEST_FILE))
    else {
        return false;
    };
    let Ok(manifest) = serde_json::from_str::<Value>(&content) else {
        return false;
    };
    if manifest["lifecycle"].as_str() == Some("stopped") {
        return false;
    }
    if manifest["pid"].as_u64() == Some(u64::from(own_pid)) {
        return false;
    }
    let Some((port, _)) = orchestrator_manifest::parse_endpoint(&content) else {
        return false;
    };
    probe(port, data_dir)
}

#[cfg(test)]
#[path = "manifest_tests.rs"]
mod tests;
