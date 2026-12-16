use crate::models::{BuiltRequest, ChannelConfig, NotifyPayload};

/// 企业微信群机器人：markdown 消息（webhook key 已含在 URL 中，无加签）。
pub fn build(config: &ChannelConfig, payload: &NotifyPayload) -> Result<BuiltRequest, String> {
    let content = format!(
        "**{}**\n{}{}",
        payload.title,
        payload.body,
        super::context_suffix(payload)
    );
    let body = serde_json::json!({
        "msgtype": "markdown",
        "markdown": { "content": content }
    });

    Ok(BuiltRequest {
        url: config.url.clone(),
        body,
        headers: vec![],
    })
}

#[cfg(test)]
#[path = "wecom_tests.rs"]
mod tests;
