use crate::models::{BuiltRequest, ChannelConfig, NotifyPayload};
use base64::Engine;
use hmac::{Hmac, Mac};
use sha2::Sha256;

/// 飞书群机器人：interactive card，配置了 secret 时在 body 里带 timestamp+sign。
pub fn build(
    config: &ChannelConfig,
    payload: &NotifyPayload,
    now_ms: i64,
) -> Result<BuiltRequest, String> {
    let template = match payload.kind.as_str() {
        "error" | "session_exited" => "red",
        "waiting_input" | "slow_tool" => "orange",
        _ => "blue",
    };
    let mut body = serde_json::json!({
        "msg_type": "interactive",
        "card": {
            "header": {
                "title": { "tag": "plain_text", "content": payload.title },
                "template": template
            },
            "elements": [{
                "tag": "div",
                "text": {
                    "tag": "lark_md",
                    "content": format!("{}{}", payload.body, super::context_suffix(payload))
                }
            }]
        }
    });

    if let Some(secret) = config.secret.as_deref().filter(|s| !s.is_empty()) {
        // 飞书签名：秒级时间戳；HmacSHA256 的 key 是 "{timestamp}\n{secret}"，data 为空
        let ts_sec = now_ms / 1000;
        let key = format!("{}\n{}", ts_sec, secret);
        let mac = Hmac::<Sha256>::new_from_slice(key.as_bytes())
            .map_err(|e| format!("飞书签名初始化失败: {}", e))?;
        let sign = base64::engine::general_purpose::STANDARD.encode(mac.finalize().into_bytes());
        body["timestamp"] = serde_json::json!(ts_sec.to_string());
        body["sign"] = serde_json::json!(sign);
    }

    Ok(BuiltRequest {
        url: config.url.clone(),
        body,
        headers: vec![],
    })
}

#[cfg(test)]
#[path = "lark_tests.rs"]
mod tests;
