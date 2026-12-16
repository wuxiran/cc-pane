//! 访问其他 CC-Panes 设备的唯一入口（docs/111、docs/112 §5）。
//!
//! 终端、设备面板、远程审批、Bot 组网都经这里：
//! - [`DeviceDirectory`]：设备 id → 端点（SSH 转发 / 直连地址择优 + 持有证明）；
//! - [`http`]：带设备令牌的请求与统一的 [`DeviceHttpError`]；
//! - [`address`]：候选地址的存活探测与令牌持有证明。

pub mod address;
mod directory;
pub mod http;

pub use directory::{AttachOutcome, DeviceDirectory, MeshPeerView};
pub use http::DeviceHttpError;
