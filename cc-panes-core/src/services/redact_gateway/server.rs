//! 网关的 HTTP 面：`/<路由 token>/<原路径>?<原 query>` → 原上游。
//!
//! 请求体整段读入（要解析 JSON），解压、脱敏后转发；响应**逐块**透传，不缓冲，
//! 状态码与响应头原样返回（不解压响应：`Content-Encoding` 跟着字节一起透传）。

use super::body::{redact_request_body, BodyOutcome};
use super::{Route, Shared};
use axum::body::{Body, Bytes};
use axum::extract::{Request, State};
use axum::http::{header, HeaderMap, HeaderName, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Router;
use std::borrow::Cow;
use std::io::Read;
use std::net::{Ipv4Addr, TcpListener};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tracing::{info, warn};

/// 请求体上限（解压前后都按它卡）。Anthropic Messages 本身上限 32MB，留一倍余量。
const MAX_BODY_BYTES: usize = 64 * 1024 * 1024;

/// 起监听：同步 bind（端口立刻可知、失败立刻可报），在自有线程 + 自有 runtime 里跑，
/// 不依赖调用方在不在 tokio 上下文里。返回端口与存活标记（线程退出时置 false）。
pub(super) fn spawn(shared: Arc<Shared>) -> std::io::Result<(u16, Arc<AtomicBool>)> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    listener.set_nonblocking(true)?;
    let port = listener.local_addr()?.port();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_name("redact-gateway-io")
        .enable_all()
        .build()?;
    let alive = Arc::new(AtomicBool::new(true));
    let flag = alive.clone();
    std::thread::Builder::new()
        .name("redact-gateway".to_string())
        .spawn(move || {
            let result = runtime.block_on(async move {
                let listener = tokio::net::TcpListener::from_std(listener)?;
                axum::serve(listener, router(shared)).await
            });
            if let Err(error) = result {
                warn!(error = %error, "[redact-gateway] listener stopped");
            }
            flag.store(false, Ordering::SeqCst);
        })?;
    Ok((port, alive))
}

fn router(shared: Arc<Shared>) -> Router {
    Router::new().fallback(handle).with_state(shared)
}

/// 错误响应：Anthropic 的 `{"type":"error","error":{...}}` 形状，OpenAI 客户端也读得出 `error.message`。
fn error_response(status: StatusCode, message: &str) -> Response {
    let body = serde_json::json!({
        "type": "error",
        "error": { "type": "redact_gateway_error", "message": format!("CC-Panes redact gateway: {message}") }
    });
    (
        status,
        [(header::CONTENT_TYPE, "application/json")],
        body.to_string(),
    )
        .into_response()
}

fn is_hop_by_hop(name: &HeaderName) -> bool {
    matches!(
        name.as_str(),
        "connection"
            | "keep-alive"
            | "proxy-connection"
            | "proxy-authenticate"
            | "proxy-authorization"
            | "te"
            | "trailer"
            | "transfer-encoding"
            | "upgrade"
    )
}

/// `/<token>/<rest>` → (token, "/<rest>")。
fn split_route(path: &str) -> (&str, &str) {
    let trimmed = path.strip_prefix('/').unwrap_or(path);
    match trimmed.find('/') {
        Some(index) => (&trimmed[..index], &trimmed[index..]),
        None => (trimmed, ""),
    }
}

fn target_url(upstream: &str, rest: &str, query: Option<&str>) -> String {
    match query {
        Some(query) => format!("{upstream}{rest}?{query}"),
        None => format!("{upstream}{rest}"),
    }
}

/// 按 `Content-Encoding`（可叠加，逆序解）解压。认不得的编码返回错误——
/// 看不见内容就不能放行（失败关闭）。没有压缩时直接借用原字节，不复制。
fn decode_body<'a>(raw: &'a [u8], encodings: &[String]) -> Result<Cow<'a, [u8]>, String> {
    let mut data: Cow<'a, [u8]> = Cow::Borrowed(raw);
    for encoding in encodings.iter().rev() {
        if encoding == "identity" {
            continue;
        }
        let mut out = Vec::new();
        let limit = MAX_BODY_BYTES as u64 + 1;
        let input: &[u8] = &data;
        let read = match encoding.as_str() {
            "gzip" | "x-gzip" => flate2::read::MultiGzDecoder::new(input)
                .take(limit)
                .read_to_end(&mut out),
            "deflate" => {
                let zlib = flate2::read::ZlibDecoder::new(input)
                    .take(limit)
                    .read_to_end(&mut out);
                if zlib.is_err() {
                    out.clear();
                    flate2::read::DeflateDecoder::new(input)
                        .take(limit)
                        .read_to_end(&mut out)
                } else {
                    zlib
                }
            }
            "br" => brotli_decompressor::Decompressor::new(input, 4096)
                .take(limit)
                .read_to_end(&mut out),
            "zstd" => match ruzstd::streaming_decoder::StreamingDecoder::new(input) {
                Ok(decoder) => decoder.take(limit).read_to_end(&mut out),
                Err(error) => Err(std::io::Error::other(error.to_string())),
            },
            other => return Err(format!("unsupported request Content-Encoding '{other}'")),
        };
        read.map_err(|error| format!("cannot decode {encoding} request body: {error}"))?;
        if out.len() > MAX_BODY_BYTES {
            return Err("decoded request body is too large".to_string());
        }
        data = Cow::Owned(out);
    }
    Ok(data)
}

/// 发给模型的端点（或声明为 JSON 的请求）：解析不了就不能原样放行。
fn must_inspect(rest: &str, headers: &HeaderMap) -> bool {
    let path = rest.split('?').next().unwrap_or(rest).trim_end_matches('/');
    let model_endpoint = [
        "/messages",
        "/messages/count_tokens",
        "/responses",
        "/chat/completions",
        "/completions",
    ]
    .iter()
    .any(|suffix| path.ends_with(suffix));
    let json = headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.to_ascii_lowercase().contains("json"));
    model_endpoint || json
}

fn content_encodings(headers: &HeaderMap) -> Vec<String> {
    headers
        .get_all(header::CONTENT_ENCODING)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .map(|value| value.trim().to_ascii_lowercase())
        .filter(|value| !value.is_empty())
        .collect()
}

/// 改写请求体；需要时去掉 `Content-Encoding`（改写后发的是明文 JSON）。
#[allow(clippy::result_large_err)]
fn prepare_body(
    shared: &Shared,
    route: &Route,
    headers: &mut HeaderMap,
    raw: Bytes,
    rest: &str,
) -> Result<Bytes, Response> {
    if raw.is_empty() {
        route.record(&[], false);
        return Ok(raw);
    }
    let encodings = content_encodings(headers);
    let decoded = decode_body(&raw, &encodings).map_err(|reason| {
        warn!(path = rest, reason = %reason, "[redact-gateway] refusing request body it cannot inspect");
        error_response(StatusCode::UNSUPPORTED_MEDIA_TYPE, &reason)
    })?;
    let mut hits = Vec::new();
    match redact_request_body(&decoded, shared.redactor(), &mut hits) {
        BodyOutcome::Unchanged => {
            route.record(&[], false);
            Ok(raw)
        }
        BodyOutcome::Unrecognized(reason) => {
            route.record(&[], true);
            let content_type = headers
                .get(header::CONTENT_TYPE)
                .and_then(|value| value.to_str().ok())
                .unwrap_or("");
            info!(
                path = rest,
                content_type,
                bytes = raw.len(),
                reason,
                "[redact-gateway] request body not recognized; forwarded unchanged"
            );
            Ok(raw)
        }
        BodyOutcome::NotJson if must_inspect(rest, headers) => {
            warn!(
                path = rest,
                bytes = raw.len(),
                "[redact-gateway] refusing a model request body it cannot parse"
            );
            Err(error_response(
                StatusCode::UNPROCESSABLE_ENTITY,
                "request body could not be parsed as JSON, so it was not forwarded unredacted",
            ))
        }
        BodyOutcome::NotJson => {
            route.record(&[], true);
            info!(
                path = rest,
                bytes = raw.len(),
                "[redact-gateway] non-JSON body on a non-model endpoint; forwarded unchanged"
            );
            Ok(raw)
        }
        BodyOutcome::Changed(out) => {
            route.record(&hits, false);
            headers.remove(header::CONTENT_ENCODING);
            Ok(Bytes::from(out))
        }
        BodyOutcome::Rejected => {
            warn!(
                path = rest,
                "[redact-gateway] could not re-encode a redacted body"
            );
            Err(error_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                "could not re-encode the redacted request body",
            ))
        }
    }
}

async fn handle(State(shared): State<Arc<Shared>>, request: Request) -> Response {
    let (parts, body) = request.into_parts();
    let (token, rest) = split_route(parts.uri.path());
    let Some(route) = shared.route(token) else {
        return error_response(StatusCode::NOT_FOUND, "unknown route (session ended?)");
    };
    let rest = rest.to_string();
    if parts.headers.contains_key(header::UPGRADE) {
        return error_response(
            StatusCode::NOT_IMPLEMENTED,
            "protocol upgrades (WebSocket) are not supported",
        );
    }
    let raw = match axum::body::to_bytes(body, MAX_BODY_BYTES).await {
        Ok(raw) => raw,
        Err(_) => return error_response(StatusCode::PAYLOAD_TOO_LARGE, "request body too large"),
    };
    // 解压 + 正则扫描是 CPU 活（长对话可达数 MB），挪出 IO 线程，别卡住别的会话的流。
    let blocking = {
        let (shared, route, rest) = (shared.clone(), route.clone(), rest.clone());
        let mut headers = parts.headers;
        tokio::task::spawn_blocking(move || {
            let outbound = prepare_body(&shared, &route, &mut headers, raw, &rest);
            (headers, outbound)
        })
        .await
    };
    let (mut headers, outbound) = match blocking {
        Ok((headers, Ok(outbound))) => (headers, outbound),
        Ok((_, Err(response))) => return response,
        Err(_) => {
            return error_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                "request inspection failed",
            )
        }
    };
    headers.remove(header::HOST);
    headers.remove(header::CONTENT_LENGTH);
    headers.remove(header::EXPECT);
    let forwarded: HeaderMap = headers
        .into_iter()
        .filter_map(|(name, value)| name.map(|name| (name, value)))
        .filter(|(name, _)| !is_hop_by_hop(name))
        .collect();
    let url = target_url(&route.upstream, &rest, parts.uri.query());
    let upstream = route
        .client
        .request(parts.method, url)
        .headers(forwarded)
        .body(outbound)
        .send()
        .await;
    match upstream {
        Ok(response) => stream_response(response),
        Err(error) => {
            let error = error.without_url();
            warn!(path = %rest, error = %error, "[redact-gateway] upstream request failed");
            error_response(
                StatusCode::BAD_GATEWAY,
                &format!("upstream request failed: {error}"),
            )
        }
    }
}

/// 响应逐块透传：状态码、响应头原样（去掉逐跳头与长度，改为分块）。
fn stream_response(response: reqwest::Response) -> Response {
    let mut builder = Response::builder().status(response.status());
    for (name, value) in response.headers() {
        if !is_hop_by_hop(name) && name != header::CONTENT_LENGTH {
            builder = builder.header(name, value);
        }
    }
    let stream = futures_util::stream::unfold(Some(response), |state| async move {
        let mut response = state?;
        match response.chunk().await {
            Ok(Some(chunk)) => Some((Ok::<Bytes, std::io::Error>(chunk), Some(response))),
            Ok(None) => None,
            Err(error) => Some((Err(std::io::Error::other(error.without_url())), None)),
        }
    });
    builder
        .body(Body::from_stream(stream))
        .unwrap_or_else(|_| error_response(StatusCode::BAD_GATEWAY, "invalid upstream response"))
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn route_split_and_target_join_keep_path_and_query() {
        assert_eq!(split_route("/tok/v1/messages"), ("tok", "/v1/messages"));
        assert_eq!(split_route("/tok"), ("tok", ""));
        assert_eq!(
            target_url("https://relay.test/api", "/v1/messages", Some("beta=true")),
            "https://relay.test/api/v1/messages?beta=true"
        );
    }

    #[test]
    fn gzip_and_identity_decode_but_unknown_encodings_are_refused() {
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(b"{\"a\":1}").unwrap();
        let gz = encoder.finish().unwrap();
        assert_eq!(
            decode_body(&gz, &["gzip".to_string()]).unwrap().as_ref(),
            b"{\"a\":1}"
        );
        assert!(matches!(
            decode_body(b"x", &["identity".to_string()]).unwrap(),
            Cow::Borrowed(b"x")
        ));
        assert!(matches!(decode_body(b"x", &[]).unwrap(), Cow::Borrowed(_)));
        assert!(decode_body(b"x", &["compress".to_string()]).is_err());
        assert!(decode_body(b"not zstd", &["zstd".to_string()]).is_err());
    }

    /// 手工拼一个 zstd 帧（单段、Raw 块）：ruzstd 只有解码器，测试不引编码器。
    pub(in crate::services::redact_gateway) fn zstd_raw_frame(content: &[u8]) -> Vec<u8> {
        assert!(content.len() < 256);
        let mut frame = vec![0x28, 0xB5, 0x2F, 0xFD, 0x20, content.len() as u8];
        let header = 1_u32 | ((content.len() as u32) << 3);
        frame.extend_from_slice(&header.to_le_bytes()[..3]);
        frame.extend_from_slice(content);
        frame
    }

    #[test]
    fn zstd_request_bodies_decode() {
        let frame = zstd_raw_frame(b"{\"a\":1}");
        assert_eq!(
            decode_body(&frame, &["zstd".to_string()]).unwrap().as_ref(),
            b"{\"a\":1}"
        );
    }

    #[test]
    fn model_endpoints_and_json_requests_must_be_inspected() {
        let empty = HeaderMap::new();
        assert!(must_inspect("/v1/messages", &empty));
        assert!(must_inspect("/v1/messages/count_tokens", &empty));
        assert!(must_inspect("/responses", &empty));
        assert!(must_inspect("/v1/chat/completions", &empty));
        assert!(!must_inspect("/v1/files", &empty));
        let mut json = HeaderMap::new();
        json.insert(
            header::CONTENT_TYPE,
            "application/json; charset=utf-8".parse().unwrap(),
        );
        assert!(must_inspect("/v1/files", &json));
    }
}
