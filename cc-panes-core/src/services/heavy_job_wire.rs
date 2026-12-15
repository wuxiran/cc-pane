//! Wire bodies shared by the desktop gate and the daemon's offline fallback.
use serde::Deserialize;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcquireBody {
    pub session_id: String,
    pub cmd: String,
    #[serde(default)]
    pub wait: bool,
    #[serde(default)]
    pub label: Option<String>,
    /// 小者优先；缺省 1。前台会话的判定留给调用方（目前 ctl 不传 → 全 1）。
    #[serde(default)]
    pub priority: Option<u8>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReleaseBody {
    pub lease_id: String,
    #[serde(default)]
    pub exit_code: Option<i32>,
    #[serde(default)]
    pub duration_ms: Option<u64>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HeartbeatBody {
    pub lease_id: String,
}

pub const OWNER_CAPABILITY: &str = "heavy_job_owner_v1";
pub const PRIVATE_PATH: &str = "/api/internal/heavy-jobs";
