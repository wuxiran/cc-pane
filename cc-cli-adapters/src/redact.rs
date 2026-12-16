//! 日志脱敏

// ============ 日志脱敏 ============

/// 启动参数日志脱敏：掩码 token 值、截断 prompt 类长参数。
/// 记录 CLI 启动命令时必须经过此函数，避免 initial prompt / system prompt /
/// MCP token 落入应用日志。
pub fn redact_args_for_log(args: &[String]) -> Vec<String> {
    args.iter()
        .map(|arg| redact_cli_text_for_log(arg))
        .collect()
}

/// 单段文本脱敏：token 掩码 + developer_instructions 整体替换 + 超长截断。
pub fn redact_cli_text_for_log(text: &str) -> String {
    let masked = mask_token_values(text);
    if let Some(rest) = masked.strip_prefix("developer_instructions=") {
        return format!(
            "developer_instructions=<redacted {} chars>",
            rest.chars().count()
        );
    }
    let char_count = masked.chars().count();
    if char_count > 120 {
        let prefix: String = masked.chars().take(60).collect();
        return format!("{prefix}…<{char_count} chars>");
    }
    masked
}

/// 掩码文本中所有 `token=<value>`（大小写不敏感）。
/// 裸值掩码到 `&`/引号/空白 为止；引号值（`token='x'` / `token="x"`）掩码引号内内容。
pub fn mask_token_values(text: &str) -> String {
    let mut masked = text.to_string();
    for needle in [
        "token=",
        "api_key=",
        "apikey=",
        "authorization=",
        "auth=",
        "header=",
    ] {
        masked = mask_assignment_values(&masked, needle);
    }
    mask_bearer_values(&masked)
}

fn mask_assignment_values(text: &str, needle: &str) -> String {
    let lower = text.to_ascii_lowercase();
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0;
    while let Some(rel) = lower[cursor..].find(needle) {
        let value_start = cursor + rel + needle.len();
        out.push_str(&text[cursor..value_start]);
        let tail = &text[value_start..];
        if matches!(needle, "authorization=" | "auth=")
            && tail.to_ascii_lowercase().starts_with("bearer ")
        {
            let value_len = tail
                .find(|character: char| {
                    character == '&'
                        || character == ','
                        || character == '"'
                        || character == '\''
                        || character == '\r'
                        || character == '\n'
                })
                .unwrap_or(tail.len());
            out.push_str("***");
            cursor = value_start + value_len;
            continue;
        }
        cursor = match tail.chars().next() {
            Some(quote @ ('\'' | '"')) => {
                let inner = &tail[1..];
                let inner_len = inner.find(quote).unwrap_or(inner.len());
                out.push(quote);
                if inner_len > 0 {
                    out.push_str("***");
                }
                // 闭引号（如有）随剩余文本一起拷贝
                value_start + 1 + inner_len
            }
            _ => {
                let value_len = tail
                    .find(|c: char| c == '&' || c == '"' || c == '\'' || c.is_whitespace())
                    .unwrap_or(tail.len());
                if value_len > 0 {
                    out.push_str("***");
                }
                value_start + value_len
            }
        };
    }
    out.push_str(&text[cursor..]);
    out
}

fn mask_bearer_values(text: &str) -> String {
    const NEEDLE: &str = "bearer ";
    let lower = text.to_ascii_lowercase();
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0;
    while let Some(relative) = lower[cursor..].find(NEEDLE) {
        let value_start = cursor + relative + NEEDLE.len();
        out.push_str(&text[cursor..value_start]);
        let value_len = text[value_start..]
            .find(|character: char| {
                character == '&'
                    || character == ','
                    || character == '"'
                    || character == '\''
                    || character.is_whitespace()
            })
            .unwrap_or(text.len() - value_start);
        if value_len > 0 {
            out.push_str("***");
        }
        cursor = value_start + value_len;
    }
    out.push_str(&text[cursor..]);
    out
}

#[cfg(test)]
#[path = "redact_tests.rs"]
mod tests;
