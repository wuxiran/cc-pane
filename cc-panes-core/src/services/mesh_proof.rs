//! Bot 组网的设备令牌「持有证明」（docs/112 §5.1）。
//!
//! 自动发现（局域网 mDNS / Tailscale）来的地址谁都能冒充：只凭免鉴权的
//! `/api/health` 探活就带 Bearer 过去，等于把设备令牌交给任何会广播
//! `_ccpanes._tcp` 的机器。发令牌之前先让对端证明它**签发过**这枚令牌：
//!
//! - 本端发 `{keyId, nonce}` 到对端免鉴权的 `POST /api/device/challenge`；
//! - 对端只存令牌的 SHA-256（`token_sha256`），按 `keyId` 找到那条记录，回
//!   `HMAC-SHA256(key = token_sha256, msg = CONTEXT + "\n" + nonce)`；
//! - 本端用同样的摘要算一遍，常量时间比对，一致才发令牌。
//!
//! 令牌明文从不出本机；`keyId` 是摘要的再摘要，泄露它推不出令牌。
//! 局限：这只证明「对面能问到签发者」，挡不住能同时连到真对端的中间人转发
//! challenge（没有 TLS 就没有信道绑定）——所以手填地址仍排在自动发现之前。

use sha2::{Digest, Sha256};

use super::device_token_service::{constant_time_eq, sha256_hex};

/// 证明的域分隔串：换协议版本时改这里。
pub const MESH_PROOF_CONTEXT: &str = "ccpanes-mesh-proof/v1";
const KEY_ID_CONTEXT: &str = "ccpanes-mesh-key-id/v1:";
const KEY_ID_LEN: usize = 16;
const BLOCK: usize = 64;
/// nonce 只收短 ASCII（不让 challenge 接口变成任意数据的签名机）。
pub const NONCE_MIN: usize = 16;
pub const NONCE_MAX: usize = 128;

/// 令牌摘要 → 公开的 key id（对端据此找记录，不暴露摘要本身）。
pub fn mesh_key_id(token_sha256_hex: &str) -> String {
    let mut id = sha256_hex(&format!("{KEY_ID_CONTEXT}{token_sha256_hex}"));
    id.truncate(KEY_ID_LEN);
    id
}

pub fn valid_nonce(nonce: &str) -> bool {
    (NONCE_MIN..=NONCE_MAX).contains(&nonce.len())
        && nonce
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

fn hmac_sha256(key: &[u8], message: &[u8]) -> [u8; 32] {
    let mut block = [0_u8; BLOCK];
    if key.len() > BLOCK {
        block[..32].copy_from_slice(&Sha256::digest(key));
    } else {
        block[..key.len()].copy_from_slice(key);
    }
    let pad = |byte: u8| block.map(|b| b ^ byte);
    let inner = Sha256::new()
        .chain_update(pad(0x36))
        .chain_update(message)
        .finalize();
    Sha256::new()
        .chain_update(pad(0x5c))
        .chain_update(inner)
        .finalize()
        .into()
}

/// `HMAC-SHA256(token_sha256, CONTEXT \n nonce)`，十六进制。
pub fn mesh_proof(token_sha256_hex: &str, nonce: &str) -> String {
    let message = format!("{MESH_PROOF_CONTEXT}\n{nonce}");
    hmac_sha256_hex(token_sha256_hex, message.as_bytes())
}

/// Shared with paired workflow approvals. Each protocol includes its own
/// context in the message and never exposes the token digest as a credential.
pub fn hmac_sha256_hex(key: &str, message: &[u8]) -> String {
    hmac_sha256(key.as_bytes(), message)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// 发起方：令牌明文 → (keyId, 期望的证明)。
pub fn expected_proof(token: &str, nonce: &str) -> (String, String) {
    let digest = sha256_hex(token.trim());
    (mesh_key_id(&digest), mesh_proof(&digest, nonce))
}

/// 发起方校验对端的回答（常量时间）。
pub fn proof_matches(expected: &str, answered: &str) -> bool {
    constant_time_eq(expected.as_bytes(), answered.trim().as_bytes())
}

#[cfg(test)]
#[path = "mesh_proof_tests.rs"]
mod tests;
