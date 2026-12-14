//! follower 受限句柄的 SQL 闸门：只放行单条 DML / 查询。
//!
//! 不是 SQL 解析器，只做词法扫描（跳过空白、`--` / `/* */` 注释、字符串和带引号的标识符），
//! 判断三件事：首个关键字、是否有第二条语句、是否带 `OR ROLLBACK` / `OR FAIL` 冲突子句。
//! 真正兜底的是执行后的 `is_autocommit()` 检查（见 `db_follower_write.rs`）。

/// 被拒绝的原因（写进错误信息）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum SqlRejection {
    /// 首个关键字不在允许列表里（PRAGMA、ATTACH、BEGIN、COMMIT、DDL……）。
    Keyword(String),
    /// 一次只能一条语句。
    MultipleStatements,
    /// `OR ROLLBACK` 会结束外层事务；`OR FAIL` 会留下半条语句的效果。
    ConflictClause(&'static str),
    /// 空语句。
    Empty,
}

impl std::fmt::Display for SqlRejection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Keyword(word) => {
                write!(f, "statement kind `{word}` is not allowed on a follower")
            }
            Self::MultipleStatements => write!(f, "only one statement per call"),
            Self::ConflictClause(clause) => {
                write!(f, "conflict clause `OR {clause}` is not allowed")
            }
            Self::Empty => write!(f, "empty statement"),
        }
    }
}

/// 查询句柄允许的首关键字。
pub(super) const READ_KEYWORDS: &[&str] = &["SELECT", "WITH", "VALUES"];
/// 写事务句柄允许的首关键字。
pub(super) const WRITE_KEYWORDS: &[&str] = &[
    "SELECT", "WITH", "VALUES", "INSERT", "REPLACE", "UPDATE", "DELETE",
];

/// 检查一条 SQL：首关键字在 `allowed` 里、只有一条语句、没有 `OR ROLLBACK` / `OR FAIL`。
pub(super) fn check(sql: &str, allowed: &[&str]) -> Result<(), SqlRejection> {
    let tokens = tokens(sql);
    let Some(first) = tokens.first() else {
        return Err(SqlRejection::Empty);
    };
    let Token::Word(first) = first else {
        return Err(SqlRejection::Keyword(";".to_string()));
    };
    if !allowed.iter().any(|k| k.eq_ignore_ascii_case(first)) {
        return Err(SqlRejection::Keyword(first.to_ascii_uppercase()));
    }
    if let Some(pos) = tokens.iter().position(|t| *t == Token::Semicolon) {
        if tokens[pos..].iter().any(|t| *t != Token::Semicolon) {
            return Err(SqlRejection::MultipleStatements);
        }
    }
    for pair in tokens.windows(2) {
        if let [Token::Word(or), Token::Word(next)] = pair {
            if or.eq_ignore_ascii_case("OR") {
                if next.eq_ignore_ascii_case("ROLLBACK") {
                    return Err(SqlRejection::ConflictClause("ROLLBACK"));
                }
                if next.eq_ignore_ascii_case("FAIL") {
                    return Err(SqlRejection::ConflictClause("FAIL"));
                }
            }
        }
    }
    Ok(())
}

#[derive(Debug, PartialEq, Eq)]
enum Token {
    /// 未加引号的单词（关键字或标识符）。
    Word(String),
    Semicolon,
    /// 其他（字符串、带引号的标识符、数字、标点）。
    Other,
}

fn tokens(sql: &str) -> Vec<Token> {
    let chars: Vec<char> = sql.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() {
            i += 1;
        } else if c == '-' && chars.get(i + 1) == Some(&'-') {
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
        } else if c == '/' && chars.get(i + 1) == Some(&'*') {
            i += 2;
            while i < chars.len() && !(chars[i] == '*' && chars.get(i + 1) == Some(&'/')) {
                i += 1;
            }
            i += 2;
        } else if matches!(c, '\'' | '"' | '`' | '[') {
            let close = if c == '[' { ']' } else { c };
            i += 1;
            while i < chars.len() {
                if chars[i] == close {
                    // SQL 用重复引号转义：'it''s'
                    if close != ']' && chars.get(i + 1) == Some(&close) {
                        i += 2;
                        continue;
                    }
                    break;
                }
                i += 1;
            }
            i += 1;
            out.push(Token::Other);
        } else if c == ';' {
            out.push(Token::Semicolon);
            i += 1;
        } else if c.is_alphanumeric() || c == '_' {
            let start = i;
            while i < chars.len()
                && (chars[i].is_alphanumeric() || chars[i] == '_' || chars[i] == '$')
            {
                i += 1;
            }
            out.push(Token::Word(chars[start..i].iter().collect()));
        } else {
            out.push(Token::Other);
            i += 1;
        }
    }
    out
}
