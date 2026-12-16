//! 响应解析与 daemon 错误映射。

use super::*;

pub(super) fn response_code(body: &str) -> Option<String> {
    serde_json::from_str::<serde_json::Value>(body)
        .ok()
        .and_then(|value| value.get("code")?.as_str().map(str::to_string))
}

pub(super) fn parse_json_response<T>(response: &str) -> AppResult<T>
where
    T: for<'de> Deserialize<'de>,
{
    let (status, body) = split_http_response(response)?;
    if !(200..300).contains(&status) {
        return Err(daemon_http_error(status, body));
    }
    serde_json::from_str(body).map_err(|error| AppError::from(error.to_string()))
}

/// daemon 因反序列化失败拒收请求（枚举新增变体但 daemon 二进制没重建）。
///
/// axum 对 body 反序列化失败返回 422，serde 的错误文本里带 `unknown variant`。
/// 这条在 CLI 工具（`CliTool`）新增变体时必踩：`tauri dev` **不重建** daemon，
/// `binaries/` 里躺着的是历史构建，新变体在 daemon 侧是未知枚举值。
/// 原始报错只有一句 `HTTP 422: ...unknown variant`，看不出该去重建什么。
///
/// **有意不收窄到 `cliTool`**：本函数服务所有 daemon 请求，评审曾建议加上
/// "错误文本必须同时提到 cliTool" 以免误报。但 unknown variant 型 422 的成因
/// 只有一个——app 发出了 daemon 的 serde 枚举不认识的值，即 daemon 比 app 旧。
/// 这对 `LaunchRuntime`、`TerminalBufferMode` 等任何枚举都成立，给出的修复动作
/// 也完全相同。收窄到 cliTool 反而会让这个守卫在下一个新增枚举上失效，
/// 而那正是它存在的意义。故提示语只说"枚举值"，不指名 CLI。
pub(super) fn stale_daemon_hint(status: u16, body: &str) -> Option<String> {
    if status != 422 || !body.contains("unknown variant") {
        return None;
    }
    // 修复指引按构建环境区分：dev 下 daemon 是手工拷进 binaries/ 的，重建即可；
    // 安装版的 daemon 随安装包分发，用户侧的正解是升级应用而不是自己编译。
    let remedy = if cfg!(debug_assertions) {
        "需 `cargo build -p cc-panes-daemon` 并把新 exe 拷到 <target-dir>/debug/binaries/，\
         再杀掉旧 daemon 重启。注意 `tauri dev` 不会重建 external binaries。"
    } else {
        "请退出应用（含托盘）让 daemon 一并退出后重新启动；若仍复现，说明安装包内的 \
         daemon 与主程序版本不一致，需要重新安装/升级。"
    };
    Some(format!(
        "daemon 二进制过旧，无法识别本次请求中的枚举值（{body}）。{remedy}"
    ))
}

pub(super) fn daemon_http_error(status: u16, body: &str) -> AppError {
    if let Some(hint) = stale_daemon_hint(status, body) {
        return AppError::coded("DAEMON_BINARY_STALE", hint);
    }
    if let Ok(value) = serde_json::from_str::<serde_json::Value>(body) {
        let code = value.get("code").and_then(serde_json::Value::as_str);
        let message = value.get("message").and_then(serde_json::Value::as_str);
        if let (Some(code), Some(message)) = (code, message) {
            let params = value
                .get("params")
                .and_then(serde_json::Value::as_object)
                .map(|params| {
                    params
                        .iter()
                        .filter_map(|(key, value)| {
                            value.as_str().map(|value| (key.clone(), value.to_string()))
                        })
                        .collect::<std::collections::HashMap<_, _>>()
                });
            return match params {
                Some(params) => AppError::coded_with_params(code, message, params),
                None => AppError::coded(code, message),
            };
        }
    }
    AppError::from(format!("daemon request failed with HTTP {status}: {body}"))
}

pub(super) fn split_http_response(response: &str) -> AppResult<(u16, &str)> {
    let (head, body): (&str, &str) = response
        .split_once("\r\n\r\n")
        .ok_or_else(|| AppError::from("invalid daemon HTTP response"))?;
    let status_line = head
        .lines()
        .next()
        .ok_or_else(|| AppError::from("missing daemon HTTP status line"))?;
    let status = status_line
        .split_whitespace()
        .nth(1)
        .ok_or_else(|| AppError::from("missing daemon HTTP status code"))?
        .parse::<u16>()
        .map_err(|error| AppError::from(format!("invalid daemon HTTP status code: {error}")))?;
    Ok((status, body))
}
