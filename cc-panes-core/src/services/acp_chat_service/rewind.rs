//! 「从这里编辑」：把会话退回到某条用户消息之前。
//!
//! 只有原生 Codex 能真正删掉后面的回合（`thread/revert`，见 `native/rewind.rs`）。ACP v1 没有
//! 对应方法（claude-agent-acp 0.70.0 也没有暴露），返回 `Unsupported`，由界面改走「重开会话 + 交接上下文」。
use super::*;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RewindRequest {
    /// 目标消息及其后全部用户消息的 blocks（图片可省略数据）；`has_previous` 时最前面多一条它的前一条。
    pub messages: Vec<Vec<Value>>,
    pub has_previous: bool,
    /// false = 只检查能不能退，不改任何东西。
    pub apply: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RewindOutcome {
    /// 能准确退回（仅检查）。
    Ready,
    /// 已退回，后面的回合不再进入模型上下文。
    Rewound,
    /// 引擎不支持，或消息对不上原生回合。会话没有改动。
    Unsupported,
}

impl AcpChatService {
    pub async fn rewind(&self, chat_id: &str, request: RewindRequest) -> AppResult<RewindOutcome> {
        let _work = self.admit_work()?;
        match self.native_session(chat_id).await {
            Some(session) => session.rewind(request).await,
            None => Ok(RewindOutcome::Unsupported),
        }
    }
}
