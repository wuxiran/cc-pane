use serde::{Deserialize, Serialize};

/// SSH 认证方式
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AuthMethod {
    Password,
    #[default]
    Key,
    Agent,
}

/// 代理协议类型
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SshProxyKind {
    Socks5,
    Http,
}

impl SshProxyKind {
    /// 稳定标识符，用于日志、UI 预览与配置解析。
    pub fn as_str(self) -> &'static str {
        match self {
            SshProxyKind::Socks5 => "socks5",
            SshProxyKind::Http => "http",
        }
    }
}

/// 每主机代理配置。
///
/// 只保存连接所需的非机密字段；代理密码一律存 keyring，
/// 既不落盘也不进内存模型，避免被序列化或写进日志。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SshProxyConfig {
    pub kind: SshProxyKind,
    pub host: String,
    pub port: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
}

impl SshProxyConfig {
    /// 是否需要代理凭据（配置了用户名即视为需要密码认证）。
    pub fn requires_credentials(&self) -> bool {
        self.username
            .as_deref()
            .map(|value| !value.trim().is_empty())
            .unwrap_or(false)
    }
}

/// 跳板机配置。
///
/// 两种形式二选一：
/// - `machine_id`：引用已保存的 SSH 机器，复用其认证方式与 keyring 凭据。
/// - 内联 `host`：直接用 `identity_file`（key）或 ssh-agent 认证。
///
/// 只支持单层跳板。被引用的跳板机若自身还配了跳板，连接时会返回明确错误。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SshJumpHost {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    #[serde(default = "default_port")]
    pub port: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity_file: Option<String>,
}

impl SshJumpHost {
    /// 是否走「引用已保存机器」的形式。
    pub fn uses_machine_reference(&self) -> bool {
        self.machine_id
            .as_deref()
            .map(|value| !value.trim().is_empty())
            .unwrap_or(false)
    }
}

/// SSH 机器配置
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SshMachine {
    pub id: String,
    pub name: String,
    pub host: String,
    #[serde(default = "default_port")]
    pub port: u16,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user: Option<String>,
    #[serde(default)]
    pub auth_method: AuthMethod,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub identity_file: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// 默认远端工作目录（连接时自动 cd，为空则用 ~）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_path: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    /// 每主机代理（可选）。为空表示直连，旧配置自动兼容。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proxy: Option<SshProxyConfig>,
    /// 跳板机（可选）。为空表示直连，旧配置自动兼容。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jump_host: Option<SshJumpHost>,
    /// 运行时标志（keyring 实时查询结果），不落盘；序列化时 false 跳过，
    /// true 必须发给前端——机器列表靠它决定是否弹密码框。
    #[serde(default, skip_serializing_if = "is_false")]
    pub has_stored_password: bool,
    /// 运行时标志：keyring 中是否存有该主机的代理密码。语义同上，不落盘。
    #[serde(default, skip_serializing_if = "is_false")]
    pub has_stored_proxy_password: bool,
    pub created_at: String,
    pub updated_at: String,
}

impl SshMachine {
    /// 该机器是否配置了非直连链路（代理或跳板）。
    ///
    /// 这类机器必须走内嵌终端：系统 `ssh` 回退不会带 ProxyCommand / -J，
    /// 静默回退会绕过代理，属于安全相关的正确性问题。
    pub fn uses_routed_connection(&self) -> bool {
        self.proxy.is_some() || self.jump_host.is_some()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SshMachineUpsertRequest {
    pub machine: SshMachine,
    #[serde(default)]
    pub remember_password: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub password_input: Option<String>,
    #[serde(default)]
    pub clear_stored_password: bool,
    /// 是否把代理密码写入系统 keyring。
    #[serde(default)]
    pub remember_proxy_password: bool,
    /// 代理密码明文，仅存在于请求生命周期内，绝不落盘或记日志。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proxy_password_input: Option<String>,
    #[serde(default)]
    pub clear_stored_proxy_password: bool,
}

fn default_port() -> u16 {
    22
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// SSH 机器配置文件包装
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SshMachineConfig {
    pub machines: Vec<SshMachine>,
}

#[cfg(test)]
#[path = "ssh_machine_tests.rs"]
mod tests;
