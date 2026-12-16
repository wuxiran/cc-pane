//! 文件传输（docs/119）的 MCP 面：`send_to_phone` 把电脑上的文件发到已配对手机。
//!
//! 只写一条 toPhone 记录；推送与下载由 cc-panes-web 进程负责（手机从那里拉）。
use super::*;
use cc_panes_core::services::{CreateToPhone, TransferService};

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct McpSendToPhoneParams {
    /// 电脑上文件的路径（绝对路径；相对路径按调用会话的项目目录解析）。必须是存在的普通文件
    pub path: String,
    /// 附言，显示在手机推送里（可选）
    #[serde(default)]
    pub note: Option<String>,
    /// 只发给某台已配对设备（设备令牌 id）；不填 = 所有已配对手机
    #[serde(default)]
    pub device_id: Option<String>,
}

/// 相对路径按项目目录补全；`~/` 展开家目录。
pub fn resolve_send_path(raw: &str, project_path: Option<&str>) -> String {
    let raw = raw.trim();
    if let Some(rest) = raw.strip_prefix("~/") {
        if let Some(home) = dirs::home_dir() {
            return home.join(rest).to_string_lossy().to_string();
        }
    }
    let path = std::path::Path::new(raw);
    if path.is_absolute() {
        return raw.to_string();
    }
    match project_path.map(str::trim).filter(|p| !p.is_empty()) {
        Some(base) => std::path::Path::new(base)
            .join(raw)
            .to_string_lossy()
            .to_string(),
        None => raw.to_string(),
    }
}

/// 推送里的发送方：「Claude Code · 项目名」，拿不到用 "Agent"。
pub fn sender_label(cli_tool: Option<&str>, project_name: Option<&str>) -> String {
    let cli = cli_tool
        .map(str::trim)
        .filter(|c| !c.is_empty())
        .map(|c| cc_cli_adapters::descriptor_for(c).map_or(c, |cli| cli.product_name));
    let project = project_name.map(str::trim).filter(|p| !p.is_empty());
    match (cli, project) {
        (Some(cli), Some(project)) => format!("{cli} · {project}"),
        (Some(cli), None) => cli.to_string(),
        (None, Some(project)) => format!("Agent · {project}"),
        (None, None) => "Agent".to_string(),
    }
}

impl McpToolHandler {
    pub async fn send_to_phone_impl(
        &self,
        params: McpSendToPhoneParams,
        extensions: &Extensions,
    ) -> String {
        let caller = self.caller_launch_record(extensions);
        let path = resolve_send_path(
            &params.path,
            caller.as_ref().map(|record| record.project_path.as_str()),
        );
        let label = sender_label(
            caller.as_ref().map(|record| record.cli_tool.as_str()),
            caller.as_ref().map(|record| record.project_name.as_str()),
        );
        let late = &self.state.late_services;
        let service = late.transfer.get().unwrap_or_else(|| {
            Arc::new(TransferService::in_data_dir(
                self.state.app_paths.data_dir(),
            ))
        });
        let paired_devices = late
            .device_tokens
            .get()
            .map(|tokens| tokens.list().len())
            .unwrap_or(0);
        info!(path = %path, "mcp::send_to_phone");
        let request = CreateToPhone {
            path,
            device_id: params.device_id,
            note: params.note,
            sender: Some("agent".to_string()),
            sender_label: Some(label),
        };
        let result = tokio::task::spawn_blocking(move || service.create_to_phone(request)).await;
        match result {
            Ok(Ok(record)) => {
                let mut response = serde_json::json!({
                    "success": true,
                    "transferId": record.id,
                    "fileName": record.file_name,
                    "size": record.size,
                    "targetDeviceId": record.target_device_id,
                    "expiresAt": record.expires_at,
                    "pairedDevices": paired_devices,
                });
                if paired_devices == 0 {
                    response["hint"] = serde_json::Value::String(
                        "还没有已配对的手机：在 设置 → Web 访问 → 其他设备 生成配对码，用 CC-Panes App 扫码配对后才能收到"
                            .to_string(),
                    );
                }
                response.to_string()
            }
            Ok(Err(error)) => format!("错误: {error}"),
            Err(error) => format!("错误: {error}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{resolve_send_path, sender_label};

    #[test]
    fn relative_paths_resolve_against_project() {
        assert_eq!(resolve_send_path("/abs/a.pdf", Some("/p")), "/abs/a.pdf");
        // Path::join 在 Windows 用 `\` 连接：期望值按平台拼
        assert_eq!(
            resolve_send_path(" out/r.pdf ", Some("/p")),
            std::path::Path::new("/p")
                .join("out/r.pdf")
                .to_string_lossy()
        );
        assert_eq!(resolve_send_path("r.pdf", None), "r.pdf");
        let home = dirs::home_dir().unwrap();
        assert_eq!(
            resolve_send_path("~/x.txt", None),
            home.join("x.txt").to_string_lossy()
        );
    }

    #[test]
    fn sender_label_prefers_cli_and_project() {
        assert_eq!(
            sender_label(Some("claude"), Some("cc-pane")),
            "Claude Code · cc-pane"
        );
        assert_eq!(sender_label(Some("codex"), None), "Codex");
        assert_eq!(sender_label(Some("gemini"), None), "Gemini CLI");
        assert_eq!(sender_label(Some("opencode"), None), "OpenCode");
        // 以前只认上面四个，其余直接显示裸 id；现在取产品名，未登记的仍原样显示
        assert_eq!(sender_label(Some("omp"), Some("p")), "Oh My Pi · p");
        assert_eq!(sender_label(Some("custom"), None), "custom");
        assert_eq!(sender_label(None, Some("p")), "Agent · p");
        assert_eq!(sender_label(Some(" "), Some(" ")), "Agent");
    }
}
