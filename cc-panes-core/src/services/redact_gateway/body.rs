//! 请求体改写：只动文本字段，结构保持不变（docs/117 §4）。
//!
//! - Anthropic Messages：`system`、`messages[].content` 的 text / tool_result / tool_use.input /
//!   纯文本 document。
//! - OpenAI Responses：`instructions`、`input`（message / function_call(_output) /
//!   custom_tool_call(_output) / local_shell_call）。OpenAI Chat：`messages[].content`、
//!   `tool_calls[].function.arguments`。
//! - 工具调用参数（`function_call.arguments` / `tool_calls[].function.arguments`）是 JSON 字符串：
//!   先解析成树逐叶子扫，命中再序列化回去；解析失败才整串扫。
//! - 块类型是**黑名单**：`thinking` / `redacted_thinking` / `reasoning` / `compaction` / 图片 /
//!   音频块，所有 `signature` / `encrypted_*` 字段、base64 的 `data` / `file_data` / `data:` URL
//!   一律不动（改了 API 会 400 或毁掉二进制内容）；其余（含未知）块的字符串叶子都扫。
//!
//! 用自带的有序 JSON 树（[`Json`]）解析：对象键顺序、重复键都原样保留，只换字符串值。
//! 没有命中时调用方转发原始字节，一个字节都不动。

use super::rules::{RedactionHit, Redactor};
use serde::de::{Deserialize, Deserializer, MapAccess, SeqAccess, Visitor};
use serde::ser::{Serialize, SerializeMap, SerializeSeq, Serializer};
use std::borrow::Cow;
use std::fmt;

/// 保序 JSON 树。
#[derive(Debug, Clone, PartialEq)]
pub enum Json {
    Null,
    Bool(bool),
    Number(serde_json::Number),
    String(String),
    Array(Vec<Json>),
    Object(Vec<(String, Json)>),
}

impl Json {
    fn get(&self, key: &str) -> Option<&Json> {
        match self {
            Json::Object(entries) => entries.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    fn get_mut(&mut self, key: &str) -> Option<&mut Json> {
        match self {
            Json::Object(entries) => entries.iter_mut().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    fn as_str(&self) -> Option<&str> {
        match self {
            Json::String(value) => Some(value),
            _ => None,
        }
    }

    fn type_tag(&self) -> Option<&str> {
        self.get("type").and_then(Json::as_str)
    }
}

impl<'de> Deserialize<'de> for Json {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct JsonVisitor;
        impl<'de> Visitor<'de> for JsonVisitor {
            type Value = Json;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("any JSON value")
            }
            fn visit_unit<E>(self) -> Result<Json, E> {
                Ok(Json::Null)
            }
            fn visit_none<E>(self) -> Result<Json, E> {
                Ok(Json::Null)
            }
            fn visit_bool<E>(self, v: bool) -> Result<Json, E> {
                Ok(Json::Bool(v))
            }
            fn visit_i64<E>(self, v: i64) -> Result<Json, E> {
                Ok(Json::Number(v.into()))
            }
            fn visit_u64<E>(self, v: u64) -> Result<Json, E> {
                Ok(Json::Number(v.into()))
            }
            fn visit_f64<E: serde::de::Error>(self, v: f64) -> Result<Json, E> {
                serde_json::Number::from_f64(v)
                    .map(Json::Number)
                    .ok_or_else(|| E::custom("non-finite number"))
            }
            fn visit_str<E>(self, v: &str) -> Result<Json, E> {
                Ok(Json::String(v.to_string()))
            }
            fn visit_string<E>(self, v: String) -> Result<Json, E> {
                Ok(Json::String(v))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Json, A::Error> {
                let mut items = Vec::with_capacity(seq.size_hint().unwrap_or(0));
                while let Some(item) = seq.next_element()? {
                    items.push(item);
                }
                Ok(Json::Array(items))
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Json, A::Error> {
                let mut entries = Vec::with_capacity(map.size_hint().unwrap_or(0));
                while let Some((key, value)) = map.next_entry::<String, Json>()? {
                    entries.push((key, value));
                }
                Ok(Json::Object(entries))
            }
        }
        deserializer.deserialize_any(JsonVisitor)
    }
}

impl Serialize for Json {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Json::Null => serializer.serialize_unit(),
            Json::Bool(v) => serializer.serialize_bool(*v),
            Json::Number(v) => v.serialize(serializer),
            Json::String(v) => serializer.serialize_str(v),
            Json::Array(items) => {
                let mut seq = serializer.serialize_seq(Some(items.len()))?;
                for item in items {
                    seq.serialize_element(item)?;
                }
                seq.end()
            }
            Json::Object(entries) => {
                let mut map = serializer.serialize_map(Some(entries.len()))?;
                for (key, value) in entries {
                    map.serialize_entry(key, value)?;
                }
                map.end()
            }
        }
    }
}

/// 一次请求体改写的结果。
#[derive(Debug, PartialEq)]
pub enum BodyOutcome {
    /// 认出了格式，没有命中：原样转发原始字节。
    Unchanged,
    /// 命中并改写：转发这份新字节。
    Changed(Vec<u8>),
    /// 是 JSON，但不是认得的请求形状：原样转发并记一条日志。
    Unrecognized(&'static str),
    /// 解析不了（已容忍孤立代理字符后仍失败，如 `1e400` 这类溢出数字）。是否放行由调用方
    /// 按端点决定：模型端点 / JSON 请求必须拒绝，否则含密钥的请求体会原样发出去。
    NotJson,
    /// 识别出了密钥却没法生成改写后的字节：拒绝转发（失败关闭）。
    Rejected,
}

/// 整块不动的类型：思考 / 推理（带签名或加密内容，改了 API 会 400）、压缩摘要、二进制载荷。
const SKIP_BLOCK_TYPES: &[&str] = &[
    "thinking",
    "redacted_thinking",
    "reasoning",
    "compaction",
    "image",
    "input_image",
    "input_audio",
];

/// 块里不扫的字段：结构标识、签名、加密内容、base64 文件载荷。
fn is_skipped_key(key: &str) -> bool {
    matches!(
        key,
        "type" | "id" | "tool_use_id" | "call_id" | "signature" | "file_data" | "media_type"
    ) || key.starts_with("encrypted")
}

/// `data:<mime>;base64,…` 形式的内联二进制。
fn is_data_url(text: &str) -> bool {
    text.starts_with("data:") && text.contains(";base64,")
}

struct Walker<'a> {
    redactor: &'a Redactor,
    hits: &'a mut Vec<RedactionHit>,
}

impl Walker<'_> {
    fn text(&mut self, value: &mut Json) {
        if let Json::String(text) = value {
            if let Cow::Owned(next) = self.redactor.redact(text, self.hits) {
                *text = next;
            }
        }
    }

    fn field(&mut self, parent: &mut Json, key: &str) {
        if let Some(value) = parent.get_mut(key) {
            self.text(value);
        }
    }

    /// 任意深度的字符串叶子（tool_use.input 这类模型给出的参数对象）。键不动。
    fn deep(&mut self, value: &mut Json) {
        match value {
            Json::String(_) => self.text(value),
            Json::Array(items) => items.iter_mut().for_each(|item| self.deep(item)),
            Json::Object(entries) => entries.iter_mut().for_each(|(_, v)| self.deep(v)),
            _ => {}
        }
    }

    /// 字符串，或内容块数组。
    fn content(&mut self, value: &mut Json) {
        match value {
            Json::String(_) => self.text(value),
            Json::Array(blocks) => blocks.iter_mut().for_each(|block| self.block(block)),
            _ => {}
        }
    }

    fn block(&mut self, block: &mut Json) {
        match block.type_tag() {
            Some(kind) if SKIP_BLOCK_TYPES.contains(&kind) => {}
            Some("tool_use") => {
                if let Some(input) = block.get_mut("input") {
                    self.deep(input);
                }
            }
            _ => self.deep_block(block),
        }
    }

    /// 块的通用扫法：字符串叶子都扫，但跳过黑名单块、签名 / 加密字段与 base64 载荷。
    fn deep_block(&mut self, value: &mut Json) {
        match value {
            Json::String(text) if is_data_url(text) => {}
            Json::String(_) => self.text(value),
            Json::Array(items) => items.iter_mut().for_each(|item| self.deep_block(item)),
            Json::Object(_) => {
                let kind = value.type_tag();
                if kind.is_some_and(|kind| SKIP_BLOCK_TYPES.contains(&kind)) {
                    return;
                }
                let is_base64 = kind == Some("base64");
                let Json::Object(entries) = value else {
                    return;
                };
                for (key, child) in entries.iter_mut() {
                    if is_skipped_key(key) || (is_base64 && key == "data") {
                        continue;
                    }
                    self.deep_block(child);
                }
            }
            _ => {}
        }
    }

    /// JSON 字符串形式的工具参数：解析成树逐叶子扫，命中才序列化回去；不是 JSON 就整串扫。
    fn arguments(&mut self, parent: &mut Json, key: &str) {
        let Some(value) = parent.get_mut(key) else {
            return;
        };
        let Json::String(raw) = value else {
            return self.deep(value);
        };
        let Ok(mut tree) = serde_json::from_str::<Json>(raw) else {
            return self.text(value);
        };
        let before = self.hits.len();
        self.deep(&mut tree);
        if self.hits.len() == before {
            return;
        }
        match serde_json::to_string(&tree) {
            Ok(next) => *raw = next,
            Err(_) => {
                // 不会发生（自己解析出的树）；退回整串扫，不能放过已识别的密钥。
                self.hits.truncate(before);
                self.text(value);
            }
        }
    }

    /// Anthropic Messages / OpenAI Chat 的一条消息。
    fn message(&mut self, message: &mut Json) {
        if let Some(content) = message.get_mut("content") {
            self.content(content);
        }
        if let Some(Json::Array(calls)) = message.get_mut("tool_calls") {
            for call in calls {
                if let Some(function) = call.get_mut("function") {
                    self.arguments(function, "arguments");
                }
            }
        }
        // OpenAI Chat 旧版 `function_call`。
        if let Some(function) = message.get_mut("function_call") {
            self.arguments(function, "arguments");
        }
    }

    /// OpenAI Responses `input[]` 的一项。
    fn response_item(&mut self, item: &mut Json) {
        match item.type_tag() {
            Some("message") | None if item.get("role").is_some() => self.message(item),
            Some(kind) if SKIP_BLOCK_TYPES.contains(&kind) => {}
            Some("function_call") => self.arguments(item, "arguments"),
            Some("custom_tool_call") => self.field(item, "input"),
            Some("function_call_output" | "custom_tool_call_output") => {
                if let Some(output) = item.get_mut("output") {
                    self.content(output);
                }
            }
            Some("local_shell_call") => {
                if let Some(Json::Array(command)) = item
                    .get_mut("action")
                    .and_then(|action| action.get_mut("command"))
                {
                    command.iter_mut().for_each(|part| self.text(part));
                }
            }
            // 未知项：字符串叶子都扫（黑名单字段照样跳过）。
            _ => self.deep_block(item),
        }
    }

    fn request(&mut self, root: &mut Json) -> bool {
        let Json::Object(_) = root else {
            return false;
        };
        let mut recognized = false;
        if let Some(system) = root.get_mut("system") {
            recognized = true;
            self.content(system);
        }
        if let Some(instructions) = root.get_mut("instructions") {
            recognized = true;
            self.text(instructions);
        }
        if let Some(Json::Array(messages)) = root.get_mut("messages") {
            recognized = true;
            messages
                .iter_mut()
                .for_each(|message| self.message(message));
        }
        match root.get_mut("input") {
            Some(input @ Json::String(_)) => {
                recognized = true;
                self.text(input);
            }
            Some(Json::Array(items)) => {
                recognized = true;
                items.iter_mut().for_each(|item| self.response_item(item));
            }
            _ => {}
        }
        recognized
    }
}

fn hex_value(bytes: &[u8]) -> Option<u16> {
    let text = std::str::from_utf8(bytes).ok()?;
    u16::from_str_radix(text, 16).ok()
}

/// 把 JSON 字符串里的孤立 UTF-16 代理转义（`\ud83d` 后面没有低位代理，或孤立的低位代理）
/// 换成 `\ufffd`。截断的 emoji 很常见，serde_json 拒收它们；等长替换，不动其余字节。
/// 没有孤立代理时返回原切片。
pub fn sanitize_lone_surrogates(bytes: &[u8]) -> Cow<'_, [u8]> {
    const REPLACEMENT: &[u8; 6] = b"\\ufffd";
    let mut out: Option<Vec<u8>> = None;
    let mut in_string = false;
    let mut index = 0;
    while index < bytes.len() {
        let byte = bytes[index];
        if !in_string {
            in_string = byte == b'"';
            index += 1;
            continue;
        }
        match byte {
            b'"' => {
                in_string = false;
                index += 1;
            }
            b'\\' if bytes.get(index + 1) == Some(&b'u') => {
                let unit = bytes.get(index + 2..index + 6).and_then(hex_value);
                let Some(unit) = unit else {
                    index += 2;
                    continue;
                };
                let is_high = (0xD800..=0xDBFF).contains(&unit);
                let is_low = (0xDC00..=0xDFFF).contains(&unit);
                let paired_low = is_high
                    && bytes.get(index + 6..index + 8) == Some(b"\\u".as_slice())
                    && bytes
                        .get(index + 8..index + 12)
                        .and_then(hex_value)
                        .is_some_and(|next| (0xDC00..=0xDFFF).contains(&next));
                if paired_low {
                    index += 12;
                } else if is_high || is_low {
                    out.get_or_insert_with(|| bytes.to_vec())[index..index + 6]
                        .copy_from_slice(REPLACEMENT);
                    index += 6;
                } else {
                    index += 6;
                }
            }
            b'\\' => index += 2,
            _ => index += 1,
        }
    }
    match out {
        Some(out) => Cow::Owned(out),
        None => Cow::Borrowed(bytes),
    }
}

/// 改写一份请求体（已解压）。
pub fn redact_request_body(
    bytes: &[u8],
    redactor: &Redactor,
    hits: &mut Vec<RedactionHit>,
) -> BodyOutcome {
    if bytes.iter().all(u8::is_ascii_whitespace) {
        return BodyOutcome::Unchanged;
    }
    let sanitized = sanitize_lone_surrogates(bytes);
    let mut root: Json = match serde_json::from_slice(&sanitized) {
        Ok(root) => root,
        Err(_) => return BodyOutcome::NotJson,
    };
    let before = hits.len();
    let recognized = Walker { redactor, hits }.request(&mut root);
    if !recognized {
        return BodyOutcome::Unrecognized("JSON shape not recognized");
    }
    if hits.len() == before {
        return BodyOutcome::Unchanged;
    }
    match serde_json::to_vec(&root) {
        Ok(out) => BodyOutcome::Changed(out),
        // 序列化自己解析出的树不会失败；万一失败也不能放行已识别出密钥的原文。
        Err(_) => BodyOutcome::Rejected,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const KEY: &str = "sk-ant-api03-AbCdEf0123456789abcdefGHIJ";

    fn run(value: serde_json::Value) -> (BodyOutcome, Vec<RedactionHit>) {
        let redactor = Redactor::new([3; 32]);
        let mut hits = Vec::new();
        let bytes = serde_json::to_vec(&value).unwrap();
        (redact_request_body(&bytes, &redactor, &mut hits), hits)
    }

    fn changed(outcome: BodyOutcome) -> serde_json::Value {
        match outcome {
            BodyOutcome::Changed(bytes) => serde_json::from_slice(&bytes).unwrap(),
            other => panic!("expected change, got {other:?}"),
        }
    }

    #[test]
    fn anthropic_text_and_tool_results_are_redacted_but_thinking_is_untouched() {
        let thinking =
            json!({"type": "thinking", "thinking": format!("saw {KEY}"), "signature": "sig=="});
        let redacted_thinking = json!({"type": "redacted_thinking", "data": format!("{KEY}")});
        let body = json!({
            "model": "claude",
            "system": [{"type": "text", "text": format!("sys {KEY}"), "cache_control": {"type": "ephemeral"}}],
            "messages": [
                {"role": "user", "content": format!("hi {KEY}")},
                {"role": "assistant", "content": [
                    thinking.clone(),
                    redacted_thinking.clone(),
                    {"type": "tool_use", "id": "t1", "name": "Bash", "input": {"command": format!("echo {KEY}")}}
                ]},
                {"role": "user", "content": [
                    {"type": "tool_result", "tool_use_id": "t1", "content": [{"type": "text", "text": format!("out {KEY}")}]},
                    {"type": "tool_result", "tool_use_id": "t2", "content": format!("plain {KEY}")}
                ]}
            ]
        });
        let (outcome, hits) = run(body.clone());
        assert_eq!(hits.len(), 5);
        let out = changed(outcome);
        let text = out.to_string();
        // 只有 thinking 两块里还留着原文。
        assert_eq!(out["messages"][1]["content"][0], thinking);
        assert_eq!(out["messages"][1]["content"][1], redacted_thinking);
        assert_eq!(text.matches(KEY).count(), 2);
        assert!(out["system"][0]["text"]
            .as_str()
            .unwrap()
            .starts_with("sys [REDACTED:anthropic_key:"));
        assert_eq!(
            out["system"][0]["cache_control"],
            json!({"type": "ephemeral"})
        );
    }

    #[test]
    fn json_structure_and_key_order_are_preserved() {
        let raw = format!(
            r#"{{"z":1,"model":"m","messages":[{{"role":"user","content":"k {KEY}"}}],"a":{{"y":2.5,"b":[true,null]}},"stream":true}}"#
        );
        let redactor = Redactor::new([3; 32]);
        let mut hits = Vec::new();
        let BodyOutcome::Changed(out) = redact_request_body(raw.as_bytes(), &redactor, &mut hits)
        else {
            panic!("expected change");
        };
        let out = String::from_utf8(out).unwrap();
        let placeholder = &hits[0];
        let expected = raw.replace(
            KEY,
            &format!(
                "[REDACTED:{}:{}]",
                placeholder.kind, placeholder.fingerprint
            ),
        );
        assert_eq!(out, expected);
    }

    #[test]
    fn same_body_redacts_to_identical_bytes() {
        let body = json!({"messages": [{"role": "user", "content": format!("{KEY} and {KEY}")}]});
        let (first, _) = run(body.clone());
        let (second, _) = run(body);
        assert_eq!(first, second);
    }

    #[test]
    fn openai_responses_and_chat_fields_are_covered() {
        let body = json!({
            "instructions": format!("i {KEY}"),
            "input": [
                {"type": "message", "role": "user", "content": [{"type": "input_text", "text": format!("u {KEY}")}]},
                {"type": "reasoning", "encrypted_content": format!("{KEY}"), "summary": []},
                {"type": "function_call", "call_id": "c", "name": "shell", "arguments": format!("{{\"cmd\":\"echo {KEY}\"}}")},
                {"type": "function_call_output", "call_id": "c", "output": format!("o {KEY}")}
            ]
        });
        let (outcome, hits) = run(body);
        assert_eq!(hits.len(), 4);
        let out = changed(outcome);
        assert_eq!(out["input"][1]["encrypted_content"], json!(KEY));
        let args: serde_json::Value =
            serde_json::from_str(out["input"][2]["arguments"].as_str().unwrap()).unwrap();
        assert!(args["cmd"].as_str().unwrap().contains("[REDACTED:"));

        let chat = json!({"messages": [
            {"role": "assistant", "content": null, "tool_calls": [{"id": "x", "type": "function", "function": {"name": "f", "arguments": format!("{{\"k\":\"{KEY}\"}}")}}]},
            {"role": "tool", "tool_call_id": "x", "content": format!("r {KEY}")}
        ]});
        let (outcome, hits) = run(chat);
        assert_eq!(hits.len(), 2);
        assert!(!changed(outcome).to_string().contains(KEY));
    }

    #[test]
    fn unknown_blocks_are_scanned_but_blacklisted_payloads_are_not() {
        let b64 = format!("{KEY}AAAA");
        let body = json!({"messages": [{"role": "user", "content": [
            {"type": "future_block", "note": format!("n {KEY}"), "nested": {"deep": [format!("d {KEY}")]}},
            {"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": b64.clone()}},
            {"type": "document", "source": {"type": "base64", "media_type": "application/pdf", "data": b64.clone()}},
            {"type": "document", "source": {"type": "text", "media_type": "text/plain", "data": format!("t {KEY}")}},
            {"type": "web_search_tool_result", "content": [{"type": "web_search_result", "title": format!("w {KEY}"), "encrypted_content": b64.clone()}]},
            {"type": "image_url", "image_url": {"url": format!("data:image/png;base64,{b64}")}},
            {"type": "text", "text": format!("x {KEY}"), "signature": b64.clone()}
        ]}]});
        let (outcome, hits) = run(body);
        assert_eq!(hits.len(), 5, "{hits:?}");
        let out = changed(outcome);
        let blocks = &out["messages"][0]["content"];
        assert!(!blocks[0].to_string().contains(KEY));
        assert_eq!(blocks[1]["source"]["data"], json!(b64));
        assert_eq!(blocks[2]["source"]["data"], json!(b64));
        assert!(!blocks[3].to_string().contains(KEY));
        assert_eq!(blocks[4]["content"][0]["encrypted_content"], json!(b64));
        assert!(!blocks[4]["content"][0]["title"].to_string().contains(KEY));
        assert!(blocks[5]["image_url"]["url"]
            .as_str()
            .unwrap()
            .contains(KEY));
        assert_eq!(blocks[6]["signature"], json!(b64));
    }

    #[test]
    fn json_arguments_are_parsed_before_scanning() {
        // `.env` 内容经 JSON 转义成 `\n`，整串扫时行首锚点失效；解析后才认得出来。
        let args = json!({"path": ".env", "content": "A=1\nDB_PASSWORD=hunter2pass\n"}).to_string();
        let body = json!({"input": [
            {"type": "function_call", "call_id": "c", "name": "write", "arguments": args.clone()},
            {"type": "function_call", "call_id": "d", "name": "raw", "arguments": format!("not json {KEY}")},
            {"type": "function_call", "call_id": "e", "name": "clean", "arguments": "{ \"a\" : 1 }"}
        ]});
        let (outcome, hits) = run(body);
        assert_eq!(hits.len(), 2, "{hits:?}");
        let out = changed(outcome);
        let parsed: serde_json::Value =
            serde_json::from_str(out["input"][0]["arguments"].as_str().unwrap()).unwrap();
        let content = parsed["content"].as_str().unwrap();
        assert!(
            content.starts_with("A=1\nDB_PASSWORD=[REDACTED:env_secret:"),
            "{content}"
        );
        assert!(!out["input"][1]["arguments"].as_str().unwrap().contains(KEY));
        // 没命中的参数一个字节都不动（含原有空格）。
        assert_eq!(out["input"][2]["arguments"], json!("{ \"a\" : 1 }"));
    }

    #[test]
    fn unknown_response_items_are_scanned_and_reasoning_is_not() {
        let body = json!({"input": [
            {"type": "reasoning", "summary": [{"type": "summary_text", "text": format!("{KEY}")}], "encrypted_content": "x"},
            {"type": "compaction", "encrypted_content": format!("{KEY}")},
            {"type": "web_search_call", "action": {"query": format!("q {KEY}")}, "id": "ws_1"}
        ]});
        let (outcome, hits) = run(body);
        assert_eq!(hits.len(), 1);
        let out = changed(outcome);
        assert_eq!(out["input"][0]["summary"][0]["text"], json!(KEY));
        assert_eq!(out["input"][1]["encrypted_content"], json!(KEY));
        assert!(!out["input"][2].to_string().contains(KEY));
    }

    #[test]
    fn unrecognized_and_clean_bodies_pass_through() {
        let redactor = Redactor::new([3; 32]);
        let mut hits = Vec::new();
        assert_eq!(
            redact_request_body(b"not json", &redactor, &mut hits),
            BodyOutcome::NotJson
        );
        assert!(matches!(
            redact_request_body(
                br#"{"foo": "sk-ant-api03-AbCdEf0123456789abcdefGHIJ"}"#,
                &redactor,
                &mut hits
            ),
            BodyOutcome::Unrecognized(_)
        ));
        assert_eq!(
            redact_request_body(
                br#"{"messages":[{"role":"user","content":"hi"}]}"#,
                &redactor,
                &mut hits
            ),
            BodyOutcome::Unchanged
        );
        assert_eq!(
            redact_request_body(b"", &redactor, &mut hits),
            BodyOutcome::Unchanged
        );
        assert!(hits.is_empty());
    }

    #[test]
    fn lone_surrogates_are_tolerated_and_secrets_still_redacted() {
        // 截断的 emoji（孤立高位代理）、孤立低位代理、正常代理对、被转义的反斜杠各一个。
        let raw = format!(
            r#"{{"messages":[{{"role":"user","content":"cut \ud83d here {KEY} \ude00 ok \ud83d\ude00 lit \\ud83d"}}]}}"#
        );
        let redactor = Redactor::new([3; 32]);
        let mut hits = Vec::new();
        let BodyOutcome::Changed(out) = redact_request_body(raw.as_bytes(), &redactor, &mut hits)
        else {
            panic!("expected the secret to be redacted despite lone surrogates");
        };
        let out: serde_json::Value = serde_json::from_slice(&out).unwrap();
        let text = out["messages"][0]["content"].as_str().unwrap();
        assert!(!text.contains(KEY));
        assert!(text.contains("cut \u{fffd} here"));
        assert!(text.contains("\u{fffd} ok \u{1f600} lit \\ud83d"), "{text}");
    }

    #[test]
    fn sanitizer_leaves_valid_json_untouched() {
        let raw = br#"{"a":"\ud83d\ude00 \\ud83d","b":"\u0041"}"#;
        assert!(matches!(sanitize_lone_surrogates(raw), Cow::Borrowed(_)));
    }

    #[test]
    fn overflowing_numbers_are_reported_as_not_json() {
        let redactor = Redactor::new([3; 32]);
        let mut hits = Vec::new();
        let raw =
            format!(r#"{{"temperature":1e400,"messages":[{{"role":"user","content":"{KEY}"}}]}}"#);
        assert_eq!(
            redact_request_body(raw.as_bytes(), &redactor, &mut hits),
            BodyOutcome::NotJson
        );
    }
}
