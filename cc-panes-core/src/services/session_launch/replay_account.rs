//! resume / fork 回到源会话当时用的供应商账号。
//!
//! 登录型账号各占一个 CLI 配置目录：换了账号，CLI 就到别的目录里找那段对话，要么找不到，
//! 要么悄悄换了身份。所以调用方只给了 resumeId / forkSessionId、没点名账号时，从启动历史
//! 里把「那次实际用的账号」放回请求。
//!
//! 这里只负责「放回去」，不负责兜底：账号后来被删了，解析层会报
//! `PROVIDER_ACCOUNT_NOT_FOUND`，由调用方原样返回——不会退回默认账号重试。

use crate::models::LaunchProviderSelection;
use crate::repository::LaunchRecord;
use crate::services::LaunchHistoryService;

fn non_empty(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|value| !value.is_empty())
}

/// 按源会话的启动记录补全 `(provider_id, provider_account_id)`。
///
/// - 调用方点了名账号：不动（他说了算，解析层校验）。
/// - 调用方要原生启动（`providerSelection = none`）：不动。
/// - 调用方点名的供应商和记录里的不是同一个：不动——账号 id 只在它所属的供应商里有意义
///   （各家都有个叫 `default` 的账号），套到别家就是换了身份。
/// - 调用方没点名供应商：连同记录里的供应商一起放回，保证账号和供应商是当时那一对。
///   启动历史记的是**解析后实际用的供应商**（继承来的也记下是哪一家），所以之后默认
///   供应商换了，恢复仍回到原来那家的原账号。
///   只有旧数据（记账号之初、供应商继承时那一列是空的）才会只放回账号、供应商照旧继承。
pub fn apply_recorded_account(
    record: Option<&LaunchRecord>,
    selection: LaunchProviderSelection,
    provider_id: &mut Option<String>,
    provider_account_id: &mut Option<String>,
) {
    if non_empty(provider_account_id.as_deref()).is_some()
        || selection == LaunchProviderSelection::None
    {
        return;
    }
    let Some(record) = record else { return };
    let Some(recorded_account) = non_empty(record.provider_account_id.as_deref()) else {
        return;
    };
    let recorded_provider = non_empty(record.provider_id.as_deref());
    match (non_empty(provider_id.as_deref()), recorded_provider) {
        (None, recorded) => {
            if let Some(recorded) = recorded {
                *provider_id = Some(recorded.to_string());
            }
        }
        (Some(requested), Some(recorded)) if requested == recorded => {}
        (Some(_), _) => return,
    }
    *provider_account_id = Some(recorded_account.to_string());
}

/// 查出源会话（resume / fork 的来源）的启动记录并补全账号。查不到记录 = 不是 CC-Panes
/// 启动的会话或旧数据，保持原请求。
pub fn replay_recorded_account(
    history: &LaunchHistoryService,
    source_session_id: Option<&str>,
    selection: LaunchProviderSelection,
    provider_id: &mut Option<String>,
    provider_account_id: &mut Option<String>,
) {
    let Some(source_session_id) = non_empty(source_session_id) else {
        return;
    };
    let record = history
        .find_by_resume_session_id(source_session_id)
        .ok()
        .flatten();
    apply_recorded_account(record.as_ref(), selection, provider_id, provider_account_id);
}

#[cfg(test)]
#[path = "replay_account_tests.rs"]
mod tests;
