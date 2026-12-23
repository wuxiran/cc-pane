//! WSL 会话里的宿主 stdio MCP：Claude 在 guest 里起 `cc-panes-ctl.exe mcp-host-stdio`，
//! 由它在 Windows 侧跑真正的命令（docs/110 批 4 补充）。
//!
//! 命令、参数与 env 序列化成**纯 ASCII** JSON，放在条目的 `env` 里经 `WSLENV` 过 interop：
//! argv 上只有子命令名，既不泄露密钥，也没有 wsl / cmd 的引号转换问题。
//! 写端是终端服务，读端是 cc-panes-ctl，两边共用本文件。

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// cc-panes-ctl 的（隐藏）子命令名。
pub const SUBCOMMAND: &str = "mcp-host-stdio";
/// 携带 [`HostStdioSpec`] 的环境变量名。
pub const SPEC_ENV: &str = "CCPANES_HOST_STDIO_SPEC";
/// Windows 单个环境变量上限 32767 个字符，留点余量。
const MAX_SPEC_LEN: usize = 32_000;

/// 要在宿主侧运行的命令。不派生 Debug：`env` / `args` 里可能有密钥。
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct HostStdioSpec {
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
}

impl HostStdioSpec {
    /// 从 Claude 形状的 stdio 条目读出；没有命令或字段类型不对返回 None。
    pub fn from_entry(entry: &Value) -> Option<Self> {
        let spec = Self::deserialize(entry).ok()?;
        (!spec.command.trim().is_empty()).then_some(spec)
    }

    /// 编码成 [`SPEC_ENV`] 的值。错误只说原因，不带内容。
    pub fn encode(&self) -> Result<String, &'static str> {
        let json = serde_json::to_string(self).map_err(|_| "cannot be serialized")?;
        let encoded = to_ascii_json(&json);
        if encoded.len() > MAX_SPEC_LEN {
            return Err("command, args and env exceed the Windows environment variable limit");
        }
        Ok(encoded)
    }

    /// 解码。serde 的报错会回显字段内容，这里换成固定文案。
    pub fn decode(raw: &str) -> Result<Self, &'static str> {
        serde_json::from_str(raw).map_err(|_| "invalid host stdio spec")
    }

    /// 展开 `${VAR}` / `${VAR:-默认值}`，规则同 Claude Code：没有值也没有默认时原样保留。
    /// 在宿主侧展开，取到的才是用户给本机启动准备的变量。
    pub fn expand(&self, lookup: &dyn Fn(&str) -> Option<String>) -> Self {
        let expand = |text: &String| expand_vars(text, lookup);
        Self {
            command: expand(&self.command),
            args: self.args.iter().map(expand).collect(),
            env: self
                .env
                .iter()
                .map(|(key, value)| (key.clone(), expand(value)))
                .collect(),
        }
    }
}

/// 非 ASCII 转 `\uXXXX`，避开 interop 的编码转换；`$` 也转掉，免得 guest 里的 Claude
/// 先用 guest 的环境变量展开 `${VAR}`。这些字符只会出现在 JSON 字符串内部。
fn to_ascii_json(json: &str) -> String {
    let mut out = String::with_capacity(json.len());
    for ch in json.chars() {
        if ch.is_ascii() && ch != '$' {
            out.push(ch);
        } else {
            for unit in ch.encode_utf16(&mut [0; 2]) {
                out.push_str(&format!("\\u{unit:04x}"));
            }
        }
    }
    out
}

fn expand_vars(text: &str, lookup: &dyn Fn(&str) -> Option<String>) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("${") {
        let body = &rest[start + 2..];
        let Some(end) = body.find('}') else {
            break;
        };
        out.push_str(&rest[..start]);
        let (name, default) = match body[..end].split_once(":-") {
            Some((name, default)) => (name, Some(default.to_string())),
            None => (&body[..end], None),
        };
        match lookup(name).or(default) {
            Some(value) => out.push_str(&value),
            None => out.push_str(&rest[start..start + 2 + end + 1]),
        }
        rest = &body[end + 1..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
#[path = "host_stdio_mcp_tests.rs"]
mod tests;
