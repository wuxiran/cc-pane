//! 密钥类敏感信息的识别与替换（docs/117 §3）。
//!
//! 只认「密钥形态」：各家 API key、JWT、PEM 私钥块、URL 里的 `user:pass@`、
//! `Bearer xxx`、`.env` 风格里敏感名等号后的值。**不做 PII / 邮箱**——那会误伤代码。
//!
//! 替换是确定性的：同一段原文永远映射成同一个 `[REDACTED:<kind>:<8 位 hex>]`。
//! 指纹是「指纹密钥 + kind + 原文」的 SHA-256 前 4 字节（8 位 hex）。指纹密钥持久化在
//! 数据目录 `redact-gateway.key`（[`super::key_file`]，app 与各代 daemon 共用），进程重启、
//! daemon 换代后占位符不变，prompt cache 前缀不被破坏；读写失败才退回进程内随机密钥。
//! 上游拿不到密钥，无法拿短指纹去撞库低熵口令。
//!
//! `env_secret` 只认「整行就是一条 env 赋值」：变量名是全大写 env 惯例
//! `[A-Z][A-Z0-9_]*`（可选 `export ` 前缀；行首可带 `cat -n` / `rg -n` 的行号、`path:行号:`
//! 或 diff 的 `+`/`-` 前缀），值是引号串或延伸到行尾 / ` #` 注释的裸值，
//! 裸值含 `()[]{},;` 或引号即视为代码（`key=lambda …`、`api_key=os.environ["X"],`）不动。
//! JSON / YAML 键值形式（`"apiKey": "…"`、`password: …`）不在覆盖范围内。

use sha2::{Digest, Sha256};
use std::borrow::Cow;
use std::sync::OnceLock;

/// 一次命中：种类 + 指纹（不含原文）。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RedactionHit {
    pub kind: &'static str,
    pub fingerprint: String,
}

/// 占位符前缀。规则必须不会再次命中占位符本身（幂等）。
pub const PLACEHOLDER_PREFIX: &str = "[REDACTED:";

type Validator = fn(&str) -> bool;

struct Rule {
    kind: &'static str,
    regex: regex::Regex,
    /// 要替换的捕获组名；`None` = 整段匹配。
    group: Option<&'static str>,
    validate: Validator,
}

fn always(_: &str) -> bool {
    true
}

fn has_digit_and_letter(value: &str) -> bool {
    value.chars().any(|c| c.is_ascii_digit()) && value.chars().any(|c| c.is_ascii_alphabetic())
}

/// 裸值（无引号）里出现这些字符就是代码而不是 env 值：调用、下标、集合字面量、参数列表。
const CODE_LIKE_CHARS: &[char] = &['(', ')', '[', ']', '{', '}', ',', ';', '"', '\''];

/// `.env` 风格的值：去掉引号后至少 6 个字符，且不是数字 / 布尔 / 变量引用 / 已有占位符。
fn env_value_is_secret(value: &str) -> bool {
    let value = value.trim_matches(|c| c == '"' || c == '\'');
    if value.chars().count() < 6 || value.starts_with(PLACEHOLDER_PREFIX) {
        return false;
    }
    if value.starts_with(['$', '<', '%', '{', '(']) || value.contains("${") {
        return false;
    }
    let lower = value.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "true" | "false" | "null" | "none" | "changeme"
    ) {
        return false;
    }
    !value
        .chars()
        .all(|c| c.is_ascii_digit() || c == '.' || c == '-')
}

/// 变量名按 `_` 切段，任一段是密钥类名字才算敏感（`MAX_TOKENS` 不算，`GITHUB_TOKEN` 算）。
pub fn is_sensitive_env_name(name: &str) -> bool {
    name.to_ascii_uppercase().split('_').any(|segment| {
        matches!(
            segment,
            "KEY" | "TOKEN" | "SECRET" | "PASSWORD" | "PASSWD" | "PWD" | "PASS" | "CREDENTIALS"
        ) || segment.ends_with("APIKEY")
            || segment.ends_with("SECRETKEY")
            || segment.ends_with("ACCESSKEY")
            || segment.ends_with("TOKEN")
            || segment.ends_with("SECRET")
            || segment.ends_with("PASSWORD")
    })
}

fn rules() -> &'static [Rule] {
    static RULES: OnceLock<Vec<Rule>> = OnceLock::new();
    RULES.get_or_init(|| {
        let rule = |kind, pattern: &str, group, validate| Rule {
            kind,
            regex: regex::Regex::new(pattern).expect("redaction rule compiles"),
            group,
            validate,
        };
        // 顺序有意义：先整块（私钥）、再结构（URL 凭据、Bearer），再各家前缀，最后 .env。
        vec![
            rule(
                "private_key",
                r"(?s)-----BEGIN (?:[A-Z0-9]+ )*PRIVATE KEY-----.*?-----END (?:[A-Z0-9]+ )*PRIVATE KEY-----",
                None,
                always,
            ),
            rule(
                "url_credentials",
                // 用户名可以为空：`redis://:pass@host`。
                r#"\b[A-Za-z][A-Za-z0-9+.\-]*://(?P<v>[^\s/:@'"<>\[\]]*:[^\s/@'"<>\[\]]+)@"#,
                Some("v"),
                always,
            ),
            rule(
                "anthropic_key",
                r"\bsk-ant-[A-Za-z0-9_\-]{20,}",
                None,
                has_digit_and_letter,
            ),
            rule(
                "openai_key",
                r"\bsk-[A-Za-z0-9_\-]{20,}",
                None,
                has_digit_and_letter,
            ),
            rule("aws_access_key", r"\b(?:AKIA|ASIA)[0-9A-Z]{16}\b", None, always),
            rule(
                "github_token",
                r"\b(?:gh[pousr]_[A-Za-z0-9]{36,}|github_pat_[A-Za-z0-9_]{22,})",
                None,
                always,
            ),
            rule("slack_token", r"\bxox[abposre]-[A-Za-z0-9\-]{10,}", None, always),
            rule("google_api_key", r"\bAIza[0-9A-Za-z_\-]{35}", None, always),
            rule(
                "jwt",
                r"\beyJ[A-Za-z0-9_\-]{5,}\.eyJ[A-Za-z0-9_\-]{5,}\.[A-Za-z0-9_\-]{10,}",
                None,
                always,
            ),
            rule(
                "bearer",
                r"(?i)\bbearer\s+(?P<v>[A-Za-z0-9._~+/\-]{16,}=*)",
                Some("v"),
                has_digit_and_letter,
            ),
            rule(
                "env_secret",
                // 整行是一条赋值：名字全大写；值是引号串，或延伸到行尾 / ` #` 注释的裸值。
                // 行首允许工具输出的前缀：`cat -n` / Read 的「行号 + tab/→」、`rg -n` 的
                // `行号:` 与 `path:行号:`、diff 的 `+` / `-`（` ` 已被前导空白覆盖）。
                r#"(?m)^(?:[ \t]*\d+(?:\t|→|:)|(?:[A-Za-z]:)?[^\s:]+:\d+:|[+\-])?[ \t]*(?:export[ \t]+)?(?P<name>[A-Z][A-Z0-9_]*)=(?:"(?P<dq>[^"\r\n]*)"|'(?P<sq>[^'\r\n]*)'|(?P<v>[^\s#][^\r\n]*?))(?:[ \t]+#[^\r\n]*)?[ \t]*\r?$"#,
                None,
                always,
            ),
        ]
    })
}

/// 进程内的脱敏器：持有指纹密钥。
pub struct Redactor {
    key: [u8; 32],
}

impl Redactor {
    pub fn new(key: [u8; 32]) -> Self {
        Self { key }
    }

    /// 随机密钥：每个宿主进程一份。
    pub fn random() -> Self {
        use rand::RngCore;
        let mut key = [0_u8; 32];
        rand::thread_rng().fill_bytes(&mut key);
        Self::new(key)
    }

    fn placeholder(&self, kind: &'static str, original: &str) -> (String, RedactionHit) {
        let mut hasher = Sha256::new();
        hasher.update(self.key);
        hasher.update(kind.as_bytes());
        hasher.update([0]);
        hasher.update(original.as_bytes());
        let digest = hasher.finalize();
        let fingerprint: String = digest[..4].iter().map(|b| format!("{b:02x}")).collect();
        (
            format!("{PLACEHOLDER_PREFIX}{kind}:{fingerprint}]"),
            RedactionHit { kind, fingerprint },
        )
    }

    /// 脱敏一段文本。没有命中时返回 `Cow::Borrowed`（调用方据此判断是否改动）。
    pub fn redact<'a>(&self, text: &'a str, hits: &mut Vec<RedactionHit>) -> Cow<'a, str> {
        let mut current: Cow<'a, str> = Cow::Borrowed(text);
        for rule in rules() {
            if let Some(next) = self.apply_rule(rule, &current, hits) {
                current = Cow::Owned(next);
            }
        }
        current
    }

    fn apply_rule(&self, rule: &Rule, text: &str, hits: &mut Vec<RedactionHit>) -> Option<String> {
        let mut out = String::new();
        let mut last = 0;
        let mut changed = false;
        for caps in rule.regex.captures_iter(text) {
            let whole = caps.get(0).expect("group 0 always matches");
            let target = if rule.kind == "env_secret" {
                if !is_sensitive_env_name(&caps["name"]) {
                    continue;
                }
                let bare = caps
                    .name("v")
                    .filter(|value| !value.as_str().contains(CODE_LIKE_CHARS));
                match caps.name("dq").or_else(|| caps.name("sq")).or(bare) {
                    Some(value) if env_value_is_secret(value.as_str()) => value,
                    _ => continue,
                }
            } else {
                match rule.group {
                    Some(group) => match caps.name(group) {
                        Some(value) => value,
                        None => continue,
                    },
                    None => whole,
                }
            };
            if !(rule.validate)(target.as_str()) {
                continue;
            }
            let (placeholder, hit) = self.placeholder(rule.kind, target.as_str());
            out.push_str(&text[last..target.start()]);
            out.push_str(&placeholder);
            last = target.end();
            hits.push(hit);
            changed = true;
        }
        if !changed {
            return None;
        }
        out.push_str(&text[last..]);
        Some(out)
    }
}

#[cfg(test)]
#[path = "rules_tests.rs"]
mod tests;
