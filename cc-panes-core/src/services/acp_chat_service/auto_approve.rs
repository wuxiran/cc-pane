//! 权限请求的自动放行规则（纯函数）：是否命中、按标题推断 kind、选哪个选项。
use serde_json::Value;

/// 通配：自动放行所有权限请求（Automations 无人值守 / 用户显式 YOLO）。
pub const AUTO_APPROVE_ALL: &str = "*";

/// 权限请求是否命中自动放行策略。`kinds` 是 ACP ToolKind 集合（read /
/// edit / execute / fetch …）；请求未带 kind 时归入 `other`——适配器省略
/// kind 的多半是自定义/MCP 工具，用户勾了「其他」才放。
pub fn auto_approves(kinds: &[String], tool_kind: Option<&str>) -> bool {
    if kinds.is_empty() {
        return false;
    }
    if kinds.iter().any(|kind| kind == AUTO_APPROVE_ALL) {
        return true;
    }
    let effective = tool_kind.filter(|kind| !kind.is_empty()).unwrap_or("other");
    kinds.iter().any(|kind| kind == effective)
}

/// 权限请求未带 kind 时按标题前缀推断（实测 Kimi CLI 的 ACP 全程不发 kind，
/// 标题形如 `Shell: echo hi` / `WriteFile: a.txt` / `StrReplaceFile: b.rs`）。
/// 只认冒号前的首个词，白名单外返回 None（→ other），不做模糊猜测。
pub fn infer_tool_kind_from_title(title: &str) -> Option<&'static str> {
    let head = title
        .split([':', ' ', '`'])
        .next()?
        .trim()
        .to_ascii_lowercase();
    match head.as_str() {
        "shell" | "bash" | "terminal" | "powershell" | "run_terminal_command" => Some("execute"),
        "writefile" | "write" | "strreplacefile" | "edit" | "search_replace" | "apply_patch"
        | "patch" | "notebookedit" => Some("edit"),
        "readfile" | "readmediafile" | "read" | "read_file" => Some("read"),
        "grep" | "glob" | "list_dir" | "search" => Some("search"),
        "fetchurl" | "webfetch" | "web_fetch" | "fetch" | "searchweb" | "websearch" => {
            Some("fetch")
        }
        _ => None,
    }
}

/// 自动放行时选哪个选项。`wildcard`（Automations / 全部放行）= 必须推进：第一
/// 个 allow，没有 allow 就取第一个。按类放行则保守：只在恰好一个 `allow_once`
/// 时选它——Cursor 的 AskQuestion、Codex 的沙箱权限档都是 N 个 allow_once 并列，
/// 那是「让用户选」而不是「同意/拒绝」，自动挑第一个等于替用户乱答。
pub fn pick_auto_approve_option(options: &[Value], wildcard: bool) -> Option<Value> {
    fn kind_of(option: &Value) -> &str {
        option.get("kind").and_then(Value::as_str).unwrap_or("")
    }
    let allow_once: Vec<&Value> = options
        .iter()
        .filter(|option| kind_of(option) == "allow_once")
        .collect();
    let any_allow: Vec<&Value> = options
        .iter()
        .filter(|option| kind_of(option).starts_with("allow"))
        .collect();
    let chosen = if wildcard {
        any_allow.first().copied().or_else(|| options.first())
    } else if allow_once.len() == 1 {
        allow_once.first().copied()
    } else if allow_once.is_empty() && any_allow.len() == 1 {
        any_allow.first().copied()
    } else {
        None
    };
    chosen.and_then(|option| option.get("optionId")).cloned()
}
