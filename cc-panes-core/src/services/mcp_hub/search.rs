//! `search_tools` 的检索：关键词命中 + 名字上的模糊（子序列）命中。纯函数，无 IO。
//!
//! 打分：名字整词等于查询 +10；名字含关键词 +3；服务器名含关键词 +2；描述含关键词 +1；
//! 关键词不在名字里、但按顺序散落在名字里（子序列，≥3 字符）+1。
//! 多关键词时至少命中一半才算匹配，避免「send email」把只含 send 的工具全拉出来。

use serde::Serialize;
use serde_json::Value;

/// 缓存里的一条工具（所属服务器 + 原样的定义）。
#[derive(Debug, Clone, PartialEq)]
pub struct HubTool {
    pub server: String,
    pub name: String,
    pub description: String,
    pub input_schema: Value,
}

/// `search_tools` 返回给模型的一条结果。
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct HubToolMatch {
    pub server: String,
    pub tool: String,
    pub summary: String,
    pub input_schema: Value,
}

pub const DEFAULT_LIMIT: usize = 10;
pub const MAX_LIMIT: usize = 50;
const SUMMARY_MAX_CHARS: usize = 160;

/// 把查询切成小写关键词。CJK 没有空格，整段保留做子串匹配。
pub fn keywords(query: &str) -> Vec<String> {
    let mut out: Vec<String> = query
        .split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '-'))
        .flat_map(|word| word.split(['_', '-']))
        .map(|word| word.trim().to_lowercase())
        .filter(|word| !word.is_empty())
        .filter(|word| word.chars().count() > 1 || !word.is_ascii())
        .collect();
    out.dedup();
    out
}

fn is_subsequence(needle: &str, haystack: &str) -> bool {
    let mut chars = haystack.chars();
    needle.chars().all(|n| chars.any(|h| h == n))
}

fn score(tool: &HubTool, query: &str, words: &[String]) -> Option<u32> {
    let name = tool.name.to_lowercase();
    let server = tool.server.to_lowercase();
    let description = tool.description.to_lowercase();
    let trimmed = query.trim().to_lowercase();
    let mut total = 0u32;
    if !trimmed.is_empty() && (name == trimmed || format!("{server}/{name}") == trimmed) {
        total += 10;
    }
    let mut hits = 0usize;
    for word in words {
        let mut word_score = 0;
        if name.contains(word.as_str()) {
            word_score += 3;
        } else if word.chars().count() >= 3 && is_subsequence(word, &name) {
            word_score += 1;
        }
        if server.contains(word.as_str()) {
            word_score += 2;
        }
        if description.contains(word.as_str()) {
            word_score += 1;
        }
        if word_score > 0 {
            hits += 1;
            total += word_score;
        }
    }
    let enough_words = words.is_empty() || hits * 2 >= words.len();
    (total > 0 && enough_words).then_some(total)
}

/// 描述的第一句，最长 160 字符。
pub fn summarize(description: &str) -> String {
    let first_line = description.trim().lines().next().unwrap_or("").trim();
    let mut end = first_line.len();
    for (idx, ch) in first_line.char_indices() {
        if ch == '。' || ((ch == '.' || ch == '!' || ch == '?') && is_sentence_end(first_line, idx))
        {
            end = idx + ch.len_utf8();
            break;
        }
    }
    let sentence = &first_line[..end];
    if sentence.chars().count() <= SUMMARY_MAX_CHARS {
        return sentence.to_string();
    }
    let cut: String = sentence.chars().take(SUMMARY_MAX_CHARS - 1).collect();
    format!("{cut}…")
}

/// `.` 后面是空白或行尾才算句末（避免把 `v1.2`、`a.b` 切断）。
fn is_sentence_end(text: &str, idx: usize) -> bool {
    text[idx + 1..]
        .chars()
        .next()
        .is_none_or(char::is_whitespace)
}

/// 在缓存的工具里检索。空查询按服务器、名字顺序列出全部（仍受 limit 限制）。
pub fn search(tools: &[HubTool], query: &str, limit: Option<usize>) -> Vec<HubToolMatch> {
    let limit = limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT);
    let words = keywords(query);
    let mut ranked: Vec<(u32, &HubTool)> = if words.is_empty() && query.trim().is_empty() {
        tools.iter().map(|tool| (0, tool)).collect()
    } else {
        tools
            .iter()
            .filter_map(|tool| score(tool, query, &words).map(|s| (s, tool)))
            .collect()
    };
    ranked.sort_by(|(sa, a), (sb, b)| {
        sb.cmp(sa)
            .then_with(|| a.server.cmp(&b.server))
            .then_with(|| a.name.cmp(&b.name))
    });
    ranked
        .into_iter()
        .take(limit)
        .map(|(_, tool)| HubToolMatch {
            server: tool.server.clone(),
            tool: tool.name.clone(),
            summary: summarize(&tool.description),
            input_schema: tool.input_schema.clone(),
        })
        .collect()
}

#[cfg(test)]
#[path = "search_tests.rs"]
mod tests;
