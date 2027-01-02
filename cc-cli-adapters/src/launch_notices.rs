//! adapter 在 `build_command` 里产生的、需要让用户看到的非致命启动提示。
//!
//! `CliCommandResult` 是各 adapter 字面构造的扁平结构，加字段要动每个 adapter；提示改走
//! 按会话 id 的进程内暂存：adapter `push`，终端服务在 `build_command` 之后 `take` 并以
//! `terminal-launch-warning` 事件推给前端。

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

/// 一条启动提示。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchNotice {
    /// 前端按它分流（`mcpNotInjected` / `skillsNotMounted` / `launchOptionAdjusted`）。
    pub kind: &'static str,
    /// 机器可读的原因（`launchDirNotRegistered`、`homeDir`、`gitRootMismatch`）。
    pub reason: &'static str,
    /// 给人看的一句话（中文）。
    pub message: String,
}

/// 「这次没注入 MCP」提示的 kind。
pub const MCP_NOT_INJECTED: &str = "mcpNotInjected";

/// 「这次没挂上 CC-Panes 技能」提示的 kind（Grok 1.0.x 没有按会话的技能参数，
/// 只能链接进启动目录，而启动目录不让写时）。
pub const SKILLS_NOT_MOUNTED: &str = "skillsNotMounted";

/// 「请求的模型 / 推理强度没有原样生效」提示的 kind（降档、与模型冲突、模型没有档位、
/// 认不出模型等；`reason` 为原因代码，`message` 说明实际用了什么）。
pub const LAUNCH_OPTION_ADJUSTED: &str = "launchOptionAdjusted";

fn store() -> &'static Mutex<HashMap<String, Vec<LaunchNotice>>> {
    static STORE: OnceLock<Mutex<HashMap<String, Vec<LaunchNotice>>>> = OnceLock::new();
    STORE.get_or_init(|| Mutex::new(HashMap::new()))
}

pub fn push(session_id: &str, notice: LaunchNotice) {
    let mut map = store().lock().unwrap_or_else(|error| error.into_inner());
    let list = map.entry(session_id.to_string()).or_default();
    if !list.contains(&notice) {
        list.push(notice);
    }
}

/// 取走本会话暂存的提示（取后清空）。
pub fn take(session_id: &str) -> Vec<LaunchNotice> {
    store()
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .remove(session_id)
        .unwrap_or_default()
}
