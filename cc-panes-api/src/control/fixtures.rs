//! 协议 v1 的金样 JSON（`cc-panes-api/testdata/control_v1/`）。
//!
//! 只在测试或 `fixtures` feature 下编译：daemon 与桌面的 dev-dependency 打开它，
//! 双侧用**同一份字节**做契约测试，任何一侧改了字段名都会挂。
//! 金样由本 crate 的 `golden_fixtures_match_canonical_values` 生成和核对；
//! 需要改协议时用 `CC_PANES_BLESS_CONTROL_GOLDEN=1` 重写，再在评审里看 diff。

/// 一份金样：消息 `type`（或 `snapshot`）、文件名、内容。
#[derive(Debug, Clone, Copy)]
pub struct Golden {
    pub kind: &'static str,
    pub file: &'static str,
    pub json: &'static str,
}

macro_rules! golden {
    ($kind:literal, $file:literal) => {
        Golden {
            kind: $kind,
            file: $file,
            json: include_str!(concat!("../../testdata/control_v1/", $file)),
        }
    };
}

/// 桌面 → daemon。
pub const UPLINKS: &[Golden] = &[
    golden!("uiProviderHello", "up_ui_provider_hello.json"),
    golden!("uiAccept", "up_ui_accept.json"),
    golden!("uiResult", "up_ui_result_ok.json"),
    golden!("uiResult", "up_ui_result_error.json"),
    golden!("uiBusy", "up_ui_busy.json"),
    golden!("launchAck", "up_launch_ack.json"),
];

/// daemon → 桌面。
pub const DOWNLINKS: &[Golden] = &[
    golden!("uiProviderWelcome", "down_ui_provider_welcome.json"),
    golden!("uiCall", "down_ui_call.json"),
    golden!("uiGo", "down_ui_go.json"),
    golden!("uiCancel", "down_ui_cancel.json"),
    golden!("orchestratorEvent", "down_orchestrator_event.json"),
];

/// `GET /api/orchestrator/snapshot` 的响应体。
pub const SNAPSHOT: Golden = golden!("snapshot", "snapshot.json");
