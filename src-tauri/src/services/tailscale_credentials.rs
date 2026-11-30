//! Tailscale 凭证管理（用户在设置里主动开启后才生效，默认关闭）。
//!
//! 三个层级（`TailscaleCredentialMode`）：
//! - `Guided`：点击时执行 `tailscale up`，把浏览器授权链接交给用户，不保存任何密钥；
//! - `AuthKey`：auth key 存系统钥匙串，点击时用它登录本机；
//! - `Api`：API 访问令牌存系统钥匙串，登录本机时现场换一把 5 分钟有效的一次性 auth key。
//!
//! 密钥只进系统钥匙串：没有钥匙串就拒绝保存，不退回明文文件。密钥值不进日志、不回传前端；
//! 交给 CLI 时走 `--auth-key=file:<临时文件>`，不出现在进程参数里。

use super::tailscale_service::{
    detect_tailscale, run_tailscale, truncate, RunOutput, TailscaleServeError,
};
use cc_panes_core::services::ProviderSecretStore;
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::time::Duration;

/// `tailscale up` 没有密钥时会打印授权链接并一直等用户去浏览器登录：拿到链接就够了。
const INTERACTIVE_TIMEOUT: Duration = Duration::from_secs(8);
const KEY_LOGIN_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TailscaleCredentialKind {
    AuthKey,
    ApiToken,
}

impl TailscaleCredentialKind {
    fn entry(self) -> &'static str {
        match self {
            Self::AuthKey => "auth-key",
            Self::ApiToken => "api-token",
        }
    }

    /// 只接受这一层对应的密钥类型，免得把权限更大的令牌误存到权限小的那一栏。
    /// auth key 一栏也接受 OAuth client secret（`tailscale up --auth-key` 原生支持）。
    fn accepts(self, value: &str) -> bool {
        let prefixes: &[&str] = match self {
            Self::AuthKey => &["tskey-auth-", "tskey-client-"],
            Self::ApiToken => &["tskey-api-"],
        };
        prefixes
            .iter()
            .any(|prefix| value.len() > prefix.len() && value.starts_with(prefix))
            && value
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    }
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TailscaleCredentialStatus {
    pub keychain_available: bool,
    pub auth_key_saved: bool,
    pub api_token_saved: bool,
}

/// 钥匙串里的 Tailscale 密钥（独立命名空间，与供应商密钥互不可见）。
pub struct TailscaleCredentialService {
    store: ProviderSecretStore,
}

impl TailscaleCredentialService {
    pub fn system() -> Self {
        Self::with_store(ProviderSecretStore::system_scoped("tailscale"))
    }

    pub fn with_store(store: ProviderSecretStore) -> Self {
        Self { store }
    }

    pub fn status(&self) -> TailscaleCredentialStatus {
        let keychain_available = self.store.is_available();
        let saved = |kind| keychain_available && matches!(self.load(kind), Ok(Some(_)));
        TailscaleCredentialStatus {
            keychain_available,
            auth_key_saved: saved(TailscaleCredentialKind::AuthKey),
            api_token_saved: saved(TailscaleCredentialKind::ApiToken),
        }
    }

    pub fn save(
        &self,
        kind: TailscaleCredentialKind,
        value: &str,
    ) -> Result<(), TailscaleServeError> {
        let value = value.trim();
        if !kind.accepts(value) {
            return Err(TailscaleServeError::InvalidCredential);
        }
        if !self.store.is_available() {
            return Err(TailscaleServeError::KeychainUnavailable);
        }
        self.store.store(kind.entry(), value).map_err(store_failure)
    }

    pub fn clear(&self, kind: TailscaleCredentialKind) -> Result<(), TailscaleServeError> {
        self.store.delete(kind.entry()).map_err(store_failure)
    }

    pub fn load(
        &self,
        kind: TailscaleCredentialKind,
    ) -> Result<Option<String>, TailscaleServeError> {
        if !self.store.is_available() {
            return Err(TailscaleServeError::KeychainUnavailable);
        }
        self.store.load(kind.entry()).map_err(store_failure)
    }

    pub fn require(&self, kind: TailscaleCredentialKind) -> Result<String, TailscaleServeError> {
        self.load(kind)?
            .ok_or(TailscaleServeError::CredentialMissing)
    }
}

/// 钥匙串错误只带条目名，不带密钥值（见 `provider_secret_service`）。
fn store_failure(error: anyhow::Error) -> TailscaleServeError {
    TailscaleServeError::Failed {
        detail: truncate(&format!("{error:#}")),
    }
}

/// 登录结果：已连上，或需要用户去浏览器完成授权。
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TailscaleLoginStatus {
    pub connected: bool,
    /// 需要在浏览器里打开完成登录的链接（只在引导登录时出现）
    pub auth_url: Option<String>,
}

const CONNECTED: TailscaleLoginStatus = TailscaleLoginStatus {
    connected: true,
    auth_url: None,
};

fn already_connected() -> Result<bool, TailscaleServeError> {
    let status = detect_tailscale();
    if !status.installed {
        return Err(TailscaleServeError::NotInstalled);
    }
    Ok(status.backend_state.as_deref() == Some("Running"))
}

/// 引导登录：执行 `tailscale up`，把它打印的授权链接交给用户。不保存任何东西。
pub fn tailscale_login_interactive() -> Result<TailscaleLoginStatus, TailscaleServeError> {
    if already_connected()? {
        return Ok(CONNECTED);
    }
    let output = run_tailscale(&["up"], INTERACTIVE_TIMEOUT)?;
    classify_interactive_login(&output)
}

/// 用 auth key 登录本机。密钥写进仅本用户可读的临时文件交给 CLI，用完即删。
pub fn tailscale_login_with_key(key: &str) -> Result<TailscaleLoginStatus, TailscaleServeError> {
    if already_connected()? {
        return Ok(CONNECTED);
    }
    let io_failure = |error: std::io::Error| TailscaleServeError::Failed {
        detail: error.to_string(),
    };
    let mut file = tempfile::NamedTempFile::new().map_err(io_failure)?;
    file.write_all(key.as_bytes()).map_err(io_failure)?;
    file.flush().map_err(io_failure)?;
    let argument = format!("--auth-key=file:{}", file.path().display());
    let output = run_tailscale(&["up", &argument], KEY_LOGIN_TIMEOUT)?;
    drop(file);
    classify_key_login(&output, key)
}

fn classify_interactive_login(
    output: &RunOutput,
) -> Result<TailscaleLoginStatus, TailscaleServeError> {
    if output.success && !output.timed_out {
        return Ok(CONNECTED);
    }
    if let Some(url) = first_https_url(&output.text) {
        return Ok(TailscaleLoginStatus {
            connected: false,
            auth_url: Some(url),
        });
    }
    Err(classify_login_failure(&output.text))
}

fn classify_key_login(
    output: &RunOutput,
    key: &str,
) -> Result<TailscaleLoginStatus, TailscaleServeError> {
    if output.success && !output.timed_out {
        return Ok(CONNECTED);
    }
    // CLI 的报错理论上不回显密钥；仍然先抹掉再给前端
    Err(classify_login_failure(&output.text.replace(key, "<key>")))
}

fn classify_login_failure(text: &str) -> TailscaleServeError {
    let lower = text.to_ascii_lowercase();
    if lower.contains("access denied")
        || lower.contains("permission denied")
        || lower.contains("--operator")
    {
        return TailscaleServeError::PermissionDenied {
            detail: truncate(text),
        };
    }
    TailscaleServeError::Failed {
        detail: if text.trim().is_empty() {
            "tailscale up timed out".to_string()
        } else {
            truncate(text)
        },
    }
}

/// `tailscale up` 的提示形如 `To authenticate, visit:\n\n\thttps://login.tailscale.com/a/abc`；
/// 自建控制面（headscale）域名不同，所以取第一个 https 链接而不是认死官方域名。
fn first_https_url(text: &str) -> Option<String> {
    text.split_whitespace()
        .find(|word| word.starts_with("https://"))
        .map(|word| word.trim_end_matches(['.', ',', ')']).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn output(success: bool, timed_out: bool, text: &str) -> RunOutput {
        RunOutput {
            success,
            timed_out,
            text: text.to_string(),
        }
    }

    #[test]
    fn interactive_login_hands_back_the_browser_link() {
        let waiting = output(
            false,
            true,
            "\nTo authenticate, visit:\n\n\thttps://login.tailscale.com/a/1a2b3c4d5e\n\n",
        );
        assert_eq!(
            classify_interactive_login(&waiting),
            Ok(TailscaleLoginStatus {
                connected: false,
                auth_url: Some("https://login.tailscale.com/a/1a2b3c4d5e".to_string()),
            })
        );
        let headscale = output(false, true, "visit: https://hs.example.com/register/xyz.");
        assert_eq!(
            classify_interactive_login(&headscale)
                .expect("link")
                .auth_url
                .as_deref(),
            Some("https://hs.example.com/register/xyz")
        );
        assert_eq!(
            classify_interactive_login(&output(true, false, "Success.")),
            Ok(CONNECTED)
        );
    }

    #[test]
    fn interactive_login_without_a_link_is_a_failure() {
        assert_eq!(
            classify_interactive_login(&output(false, true, "")),
            Err(TailscaleServeError::Failed {
                detail: "tailscale up timed out".to_string()
            })
        );
        assert!(matches!(
            classify_interactive_login(&output(
                false,
                false,
                "Access denied: checkprefs access denied\nUse 'sudo tailscale up' or 'tailscale set --operator=$USER'"
            )),
            Err(TailscaleServeError::PermissionDenied { .. })
        ));
    }

    #[test]
    fn key_login_failure_never_echoes_the_key() {
        let key = "tskey-auth-kABC123CNTRL-secretsecretsecret";
        let failed = output(
            false,
            false,
            &format!("backend error: invalid key: {key} not valid"),
        );
        let Err(TailscaleServeError::Failed { detail }) = classify_key_login(&failed, key) else {
            panic!("expected failure");
        };
        assert!(!detail.contains(key));
        assert!(detail.contains("invalid key"));
        assert_eq!(
            classify_key_login(&output(true, false, ""), key),
            Ok(CONNECTED)
        );
    }

    #[test]
    fn each_slot_only_accepts_its_own_key_type() {
        let service = TailscaleCredentialService::with_store(ProviderSecretStore::memory());
        assert_eq!(
            service.save(TailscaleCredentialKind::AuthKey, "tskey-api-kABC-secret"),
            Err(TailscaleServeError::InvalidCredential)
        );
        assert_eq!(
            service.save(TailscaleCredentialKind::ApiToken, "tskey-auth-kABC-secret"),
            Err(TailscaleServeError::InvalidCredential)
        );
        for bad in [
            "",
            "tskey-auth-",
            "hunter2",
            "tskey-auth-abc def",
            "tskey-auth-a\nb",
        ] {
            assert_eq!(
                service.save(TailscaleCredentialKind::AuthKey, bad),
                Err(TailscaleServeError::InvalidCredential),
                "{bad:?}"
            );
        }
        assert_eq!(
            service.save(
                TailscaleCredentialKind::AuthKey,
                "  tskey-auth-kABC-secret\n"
            ),
            Ok(())
        );
        assert_eq!(
            service.save(TailscaleCredentialKind::AuthKey, "tskey-client-kABC-secret"),
            Ok(())
        );
    }

    #[test]
    fn saved_keys_are_reported_but_never_returned_in_status() {
        let service = TailscaleCredentialService::with_store(ProviderSecretStore::memory());
        assert_eq!(
            service.status(),
            TailscaleCredentialStatus {
                keychain_available: true,
                auth_key_saved: false,
                api_token_saved: false,
            }
        );
        assert_eq!(
            service.require(TailscaleCredentialKind::ApiToken),
            Err(TailscaleServeError::CredentialMissing)
        );
        service
            .save(TailscaleCredentialKind::ApiToken, "tskey-api-kABC-secret")
            .expect("save");
        assert!(service.status().api_token_saved);
        assert!(!service.status().auth_key_saved);
        assert_eq!(
            service
                .require(TailscaleCredentialKind::ApiToken)
                .as_deref(),
            Ok("tskey-api-kABC-secret")
        );
        service
            .clear(TailscaleCredentialKind::ApiToken)
            .expect("clear");
        assert!(!service.status().api_token_saved);
    }

    #[test]
    fn without_a_keychain_nothing_is_saved() {
        let service = TailscaleCredentialService::with_store(ProviderSecretStore::unavailable());
        assert!(!service.status().keychain_available);
        assert_eq!(
            service.save(TailscaleCredentialKind::AuthKey, "tskey-auth-kABC-secret"),
            Err(TailscaleServeError::KeychainUnavailable)
        );
        assert_eq!(
            service.require(TailscaleCredentialKind::AuthKey),
            Err(TailscaleServeError::KeychainUnavailable)
        );
    }
}
