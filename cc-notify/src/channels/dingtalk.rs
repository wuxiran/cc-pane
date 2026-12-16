use crate::models::{BuiltRequest, ChannelConfig, NotifyPayload};
use base64::Engine;
use hmac::{Hmac, Mac};
use sha2::Sha256;

/// 钉钉群机器人：markdown 消息，配置了 secret 时走加签模式。
pub fn build(
    config: &ChannelConfig,
    payload: &NotifyPayload,
    now_ms: i64,
) -> Result<BuiltRequest, String> {
    let url = match config.secret.as_deref().filter(|s| !s.is_empty()) {
        Some(secret) => signed_url(&config.url, secret, now_ms)?,
        None => config.url.clone(),
    };

    let text = format!(
        "### {}\n{}{}",
        payload.title,
        payload.body,
        super::context_suffix(payload)
    );
    let body = serde_json::json!({
        "msgtype": "markdown",
        "markdown": { "title": payload.title, "text": text }
    });

    Ok(BuiltRequest {
        url,
        body,
        headers: vec![],
    })
}

/// 钉钉加签：HmacSHA256(key=secret, data="{timestamp}\n{secret}") → base64 → urlencode，
/// 追加 &timestamp=..&sign=.. 到 webhook URL。
fn signed_url(base_url: &str, secret: &str, now_ms: i64) -> Result<String, String> {
    let string_to_sign = format!("{}\n{}", now_ms, secret);
    let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes())
        .map_err(|e| format!("钉钉加签初始化失败: {}", e))?;
    mac.update(string_to_sign.as_bytes());
    let sign = base64::engine::general_purpose::STANDARD.encode(mac.finalize().into_bytes());
    let sign = urlencoding::encode(&sign).into_owned();
    let sep = if base_url.contains('?') { '&' } else { '?' };
    Ok(format!("{base_url}{sep}timestamp={now_ms}&sign={sign}"))
}

#[cfg(test)]
#[path = "dingtalk_tests.rs"]
mod tests;
