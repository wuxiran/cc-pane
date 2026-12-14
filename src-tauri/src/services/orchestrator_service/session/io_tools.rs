//! 会话 I/O MCP 工具（`session_io_tool_router`）：write / submit / status / wait / list / kill /
//! notify / send_to_phone / ccchan_say / output，以及终端转义解码 `decode_terminal_escapes`。
use super::*;

/// get_session_output 不传 lines 时的默认尾部行数。
const DEFAULT_SESSION_OUTPUT_LINES: usize = 50;

/// MCP/REST 边界的容错转义解码。
///
/// 模型经常写出 `"\\x03"` 这类 JSON 表达不了的转义，反序列化后落到这里是
/// 字面的 `\`、`x`、`0`、`3` 四个字符，原样写进 PTY 就是"不报错也没效果"。
/// 这里把字面量 `\xNN` / `\uNNNN` / `\e` / `\r` / `\n` / `\t` / `\0` 还原成真字符，
/// 真控制字节本身不含反斜杠，因此该变换对已正确转义的输入是幂等的。
/// 想发字面反斜杠时用 `\\` 表示。
pub(super) fn decode_terminal_escapes(input: &str) -> String {
    fn take_hex(chars: &[char], start: usize, len: usize) -> Option<char> {
        let digits: String = chars.get(start..start + len)?.iter().collect();
        if !digits.chars().all(|c| c.is_ascii_hexdigit()) {
            return None;
        }
        char::from_u32(u32::from_str_radix(&digits, 16).ok()?)
    }

    let chars: Vec<char> = input.chars().collect();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < chars.len() {
        if chars[i] != '\\' || i + 1 >= chars.len() {
            out.push(chars[i]);
            i += 1;
            continue;
        }
        match chars[i + 1] {
            '\\' => {
                out.push('\\');
                i += 2;
            }
            'x' => match take_hex(&chars, i + 2, 2) {
                Some(c) => {
                    out.push(c);
                    i += 4;
                }
                None => {
                    out.push(chars[i]);
                    i += 1;
                }
            },
            'u' => match take_hex(&chars, i + 2, 4) {
                Some(c) => {
                    out.push(c);
                    i += 6;
                }
                None => {
                    out.push(chars[i]);
                    i += 1;
                }
            },
            'e' => {
                out.push('\u{1b}');
                i += 2;
            }
            'r' => {
                out.push('\r');
                i += 2;
            }
            'n' => {
                out.push('\n');
                i += 2;
            }
            't' => {
                out.push('\t');
                i += 2;
            }
            '0' => {
                out.push('\0');
                i += 2;
            }
            // 未知转义原样保留，避免吞掉用户真想发的字符
            _ => {
                out.push(chars[i]);
                i += 1;
            }
        }
    }
    out
}

impl McpToolHandler {
    fn ccchan_say_impl(
        &self,
        text: &str,
        duration_ms: Option<u64>,
    ) -> std::result::Result<serde_json::Value, String> {
        emit_ccchan_say(self.state.ui.as_ref(), text, duration_ms)
    }
}

/// MCP `trigger_notification`：默认 `source = "mcp"`，错误串 `错误: …`。
pub(super) fn mcp_trigger_notification(
    notifier: &dyn ports::OrchestratorNotifier,
    request: NotificationRequest,
) -> String {
    match ports::trigger_with_default_source(notifier, request, "mcp") {
        Ok(result) => serde_json::to_string(&result).unwrap_or_else(|_| {
            "{\"sent\":false,\"skipped\":true,\"reason\":\"serialization_failed\"}".to_string()
        }),
        Err(error) => format!("错误: {}", error),
    }
}

#[tool_router(router = session_io_tool_router, vis = "pub(super)")]
impl McpToolHandler {
    // ============ PTY Control Tools ============

    /// 向会话原样写入文本或控制键（不补回车）。发命令 / prompt 用 submit_to_session。
    #[tool]
    async fn write_to_session(
        &self,
        Parameters(params): Parameters<McpWriteToSessionParams>,
    ) -> String {
        info!(session_id = %params.session_id, text_len = params.text.len(), "mcp::write_to_session");
        let sid = params.session_id.clone();
        // 容错：把模型写出的字面量转义（如 "\\x03"）还原成真控制字节。
        let txt = decode_terminal_escapes(&params.text);
        match backend_call(&self.state, move |backend| backend.write(&sid, &txt)).await {
            Ok(()) => serde_json::json!({
                "success": true,
                "sessionId": params.session_id,
            })
            .to_string(),
            Err(e) => {
                error!(session_id = %params.session_id, err = %e, "mcp::write_to_session failed");
                format!("错误: 写入会话 '{}' 失败: {}", params.session_id, e)
            }
        }
    }

    /// 向会话提交一段文本并回车（slash 命令、prompt）。控制键用 write_to_session。
    #[tool]
    async fn submit_to_session(
        &self,
        Parameters(params): Parameters<McpSubmitToSessionParams>,
    ) -> String {
        info!(session_id = %params.session_id, text_len = params.text.len(), "mcp::submit_to_session");
        // 安全网：长文本外部化为文件，避免 PTY 处理异常
        let fallback_dir = self
            .state
            .app_paths
            .data_dir()
            .to_string_lossy()
            .to_string();
        let effective_text = externalize_long_prompt(
            &fallback_dir,
            &uuid::Uuid::new_v4().to_string(),
            params.text,
        );
        match submit_text_to_session(
            self.state.terminal_backend.backend(),
            &params.session_id,
            &effective_text,
        )
        .await
        {
            Ok(()) => serde_json::json!({
                "success": true,
                "sessionId": params.session_id,
            })
            .to_string(),
            Err(e) => {
                error!(session_id = %params.session_id, err = %e, "mcp::submit_to_session failed");
                format!("错误: 提交到会话 '{}' 失败: {}", params.session_id, e)
            }
        }
    }

    /// 查会话当前状态与最近输出时间；卡在审批框时 status=waitingInput 并带 pendingApproval。
    #[tool]
    async fn get_session_status(
        &self,
        Parameters(params): Parameters<McpGetSessionStatusParams>,
    ) -> String {
        debug!(session_id = %params.session_id, "mcp::get_session_status");
        match query_session_status_detailed(&self.state, &params.session_id).await {
            Ok(Some(status)) => session_status_json(&status).to_string(),
            Ok(None) => format!("错误: 会话 '{}' 不存在", params.session_id),
            Err(e) => format!("错误: 获取会话状态失败: {}", e),
        }
    }

    /// 阻塞直到会话进入 waitFor 任一状态或超时；超时后再调即可续等。
    #[tool]
    async fn wait_for_session(
        &self,
        Parameters(params): Parameters<McpWaitForSessionParams>,
    ) -> String {
        if params.wait_for.is_empty() {
            return "错误: waitFor 至少需要一个目标状态".to_string();
        }
        let session_id = match (params.session_id, params.launch_id) {
            (Some(session_id), None) if !session_id.trim().is_empty() => session_id,
            (None, Some(launch_id)) if !launch_id.trim().is_empty() => {
                let lookup_id = launch_id.clone();
                match backend_call(&self.state, move |backend| {
                    backend.find_session_id_by_launch_id(&lookup_id)
                })
                .await
                {
                    Ok(Some(session_id)) => session_id,
                    Ok(None) => return format!("错误: launchId '{}' 对应的会话不存在", launch_id),
                    Err(error) => return format!("错误: 解析 launchId 失败: {}", error),
                }
            }
            (Some(_), Some(_)) => return "错误: sessionId 与 launchId 只能提供一个".to_string(),
            _ => return "错误: 必须提供 sessionId 或 launchId".to_string(),
        };
        let timeout_ms = normalized_wait_timeout_ms(params.timeout_ms);
        info!(
            session_id = %session_id,
            timeout_ms,
            wait_for = ?params.wait_for,
            "mcp::wait_for_session"
        );

        let query_state = self.state.clone();
        let query_session_id = session_id.clone();
        match wait_for_session_with_query(
            self.state.session_state_machine.clone(),
            session_id,
            params.wait_for,
            std::time::Duration::from_millis(timeout_ms),
            move || {
                let state = query_state.clone();
                let session_id = query_session_id.clone();
                async move { query_session_status(&state, &session_id).await }
            },
        )
        .await
        {
            Ok(result) => serde_json::to_string(&result)
                .unwrap_or_else(|error| format!("错误: 序列化等待结果失败: {}", error)),
            Err(error) => format!("错误: 等待会话状态失败: {}", error),
        }
    }

    /// 列出所有活跃终端会话：sessionId、status、lastOutputAt（卡审批框时带 pendingApproval），
    /// 能定位到面板时另带 tabId、tabTitle、layoutId、layoutName、paneId、projectPath、cliTool。
    #[tool]
    async fn list_sessions(&self) -> String {
        debug!("mcp::list_sessions");
        tab_messaging::list_sessions_json(&self.state).await
    }

    /// 终止指定的终端会话。会话将被立即关闭，PTY 进程被终止。
    #[tool]
    async fn kill_session(&self, Parameters(params): Parameters<McpKillSessionParams>) -> String {
        info!(session_id = %params.session_id, "mcp::kill_session");
        let sid = params.session_id.clone();
        match backend_call(&self.state, move |backend| {
            backend.kill_with_reason(&sid, KillReason::Mcp)
        })
        .await
        {
            Ok(()) => serde_json::json!({
                "success": true,
                "sessionId": params.session_id,
            })
            .to_string(),
            Err(e) => {
                error!(session_id = %params.session_id, err = %e, "mcp::kill_session failed");
                format!("错误: 终止会话 '{}' 失败: {}", params.session_id, e)
            }
        }
    }

    /// 发桌面通知 + 右下角卡片。requiresInput=true 时卡片带输入框，回复写回 sessionId 会话。
    #[tool]
    async fn trigger_notification(
        &self,
        Parameters(params): Parameters<McpTriggerNotificationParams>,
    ) -> String {
        mcp_trigger_notification(self.state.notifier.as_ref(), params.into())
    }

    /// 把电脑上的一个文件发到已配对的手机（CC-Panes App）：手机收到推送后自动下载，存进「文件」App。
    /// path 用绝对路径（相对路径按当前项目目录解析）；note 是显示在推送里的附言；
    /// deviceId 不填 = 发给所有已配对手机。适合把生成的报告 / 截图 / 安装包直接交给用户。
    #[tool]
    async fn send_to_phone(
        &self,
        Parameters(params): Parameters<transfer_tools::McpSendToPhoneParams>,
        extensions: Extensions,
    ) -> String {
        self.send_to_phone_impl(params, &extensions).await
    }

    /// 让 cc酱浮窗说一句话（轻量提醒）。
    #[tool]
    async fn ccchan_say(&self, Parameters(params): Parameters<McpCcChanSayParams>) -> String {
        match self.ccchan_say_impl(&params.text, params.duration_ms) {
            Ok(result) => result.to_string(),
            Err(error) => format!("错误: {}", error),
        }
    }

    /// 读会话最近输出（纯文本，默认尾部 50 行）。可读取的保留输出由后端归档策略决定。
    #[tool]
    async fn get_session_output(
        &self,
        Parameters(params): Parameters<McpGetSessionOutputParams>,
    ) -> String {
        // 默认只给尾部 50 行：这是长任务里最常被反复调的工具，全量缓冲会把上下文吃光。
        // 显式 lines=0 才给全部。
        let lines_param = params.lines.unwrap_or(DEFAULT_SESSION_OUTPUT_LINES);
        debug!(session_id = %params.session_id, lines = lines_param, "mcp::get_session_output");
        let sid = params.session_id.clone();
        match backend_call(&self.state, move |backend| {
            backend.get_session_output(&sid, lines_param)
        })
        .await
        {
            Ok(output) => {
                // 只回 content：之前 lines 数组 + content 字串是同一份文本发两遍。
                let content = output.lines.join("\n");
                let mut response = serde_json::json!({
                    "sessionId": output.session_id,
                    "content": content,
                    "lineCount": output.lines.len(),
                });
                // Preserve the optional R2 evidence fields when a new daemon
                // provides them. Old daemons serialize no fields, so absence
                // stays absence; never infer exit/retention from the buffer.
                if let Ok(serialized) = serde_json::to_value(&output) {
                    for key in ["exited", "retained"] {
                        if let Some(value) = serialized.get(key) {
                            response[key] = value.clone();
                        }
                    }
                }
                response.to_string()
            }
            Err(e) => {
                format!(
                    "错误: 会话 '{}' 不存在或没有可读取的保留输出: {}",
                    params.session_id, e
                )
            }
        }
    }
}

// MCP 参数在 cc-panes-orchestrator；`NotificationRequest` 是 src-tauri 类型，转换留在宿主。
impl From<McpTriggerNotificationParams> for NotificationRequest {
    fn from(value: McpTriggerNotificationParams) -> Self {
        Self {
            kind: value.kind,
            title: value.title,
            body: value.body,
            source: value.source,
            scope: value.scope,
            dedupe_key: value.dedupe_key,
            group_key: value.group_key,
            only_when_unfocused: value.only_when_unfocused,
            metadata: value.metadata,
            session_id: value.session_id,
            requires_input: value.requires_input,
            input_placeholder: value.input_placeholder,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decode_terminal_escapes_cases() {
        let cases = [
            // 模型写 "\\x03" 时到达的是字面 \ x 0 3。
            ("\\x03", "\u{3}"),
            ("\\u001b[Z", "\u{1b}[Z"),
            ("\\e", "\u{1b}"),
            ("\\r", "\r"),
            ("\\n\\t\\0", "\n\t\u{0}"),
            // 想发字面 \x03 的用户写 \\x03（JSON 里是 "\\\\x03"）。
            ("\\\\x03", "\\x03"),
            ("C:\\\\tmp", "C:\\tmp"),
            // 非转义序列原样保留，不吞字符。
            ("\\q", "\\q"),
            ("\\xZZ", "\\xZZ"),
            ("\\u12", "\\u12"),
            ("trailing\\", "trailing\\"),
        ];
        for (input, expected) in cases {
            assert_eq!(decode_terminal_escapes(input), expected, "input: {input:?}");
        }

        // 已经是真控制字节的输入不受影响（不含反斜杠）。
        for raw in ["\u{1b}", "\u{1b}[Z", "\u{3}", "\r", "hello world"] {
            assert_eq!(decode_terminal_escapes(raw), raw);
            assert_eq!(decode_terminal_escapes(&decode_terminal_escapes(raw)), raw);
        }
    }
}
