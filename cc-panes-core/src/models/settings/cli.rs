//! 按 CLI 配置的启动命令与额外账号目录。

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CliLauncherSettings {
    #[serde(default)]
    pub overrides: HashMap<String, CliLauncherOverride>,
}

impl CliLauncherSettings {
    pub fn command_for(&self, cli_tool_id: &str) -> Option<&str> {
        self.overrides
            .get(cli_tool_id)
            .and_then(|override_value| override_value.command())
    }

    pub fn merge_missing_defaults(&mut self) {
        self.overrides = self
            .overrides
            .drain()
            .filter_map(|(cli_tool_id, mut override_value)| {
                let cli_tool_id = cli_tool_id.trim().to_string();
                if cli_tool_id.is_empty() {
                    return None;
                }
                override_value.command = override_value.command.trim().to_string();
                if override_value.command.is_empty() {
                    None
                } else {
                    Some((cli_tool_id, override_value))
                }
            })
            .collect();
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CliLauncherOverride {
    #[serde(default)]
    pub command: String,
}

impl CliLauncherOverride {
    pub fn command(&self) -> Option<&str> {
        let command = self.command.trim();
        (!command.is_empty()).then_some(command)
    }
}

/// 额外账号目录：默认位置之外，各 CLI 还有哪些配置目录。写法与校验见 `services::account_dirs`。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountDirSettings {
    #[serde(default)]
    pub clis: HashMap<String, CliAccountDirs>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CliAccountDirs {
    #[serde(default)]
    pub dirs: Vec<String>,
    /// 内容是当前账号名的文件；账号名替换 `dirs` 里的 `*` 得到当前账号目录。
    #[serde(default)]
    pub current_account_file: Option<String>,
}

impl AccountDirSettings {
    /// 去掉首尾空白、空行、重复项和整条为空的 CLI。
    pub(super) fn normalize(&mut self) {
        self.clis = self
            .clis
            .drain()
            .filter_map(|(cli, config)| {
                let cli = cli.trim().to_string();
                let mut dirs: Vec<String> = Vec::new();
                for dir in config.dirs {
                    let dir = dir.trim();
                    if !dir.is_empty() && !dirs.iter().any(|known| known == dir) {
                        dirs.push(dir.to_string());
                    }
                }
                let current_account_file = config
                    .current_account_file
                    .map(|file| file.trim().to_string())
                    .filter(|file| !file.is_empty());
                let empty = cli.is_empty() || (dirs.is_empty() && current_account_file.is_none());
                (!empty).then_some((
                    cli,
                    CliAccountDirs {
                        dirs,
                        current_account_file,
                    },
                ))
            })
            .collect();
    }
}
