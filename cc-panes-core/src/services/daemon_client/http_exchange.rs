//! 阻塞式 HTTP/1.1 单次收发：发请求并按定界读完响应。

use super::*;

pub(super) struct HttpExchange {
    /// 完整响应文本（状态行 + 头 + 已解码的 body），供 `split_http_response` 消费。
    pub(super) response: String,
    /// 连接是否还能复用：有确定的 body 边界且对端没要求关闭。
    pub(super) reusable: bool,
}

pub(super) enum ExchangeError {
    /// Failed before receiving response bytes. The peer may still have applied the
    /// request (including after a partial write); this does not authorize replay.
    Stale(AppError),
    Io(AppError),
}

/// 响应 body 的定界方式。
enum BodyFraming {
    ContentLength(usize),
    Chunked,
    /// 既无 Content-Length 也非 chunked：读到对端关闭为止（HTTP/1.0 风格）。
    UntilClose,
}

struct ResponseHead {
    framing: BodyFraming,
    connection_close: bool,
}

/// 按 RFC 9112 §6.3 规则 1：1xx / 204 / 304 响应没有 body，与是否带 Content-Length 无关。
/// hyper（daemon 侧 axum）给 204 既不发 Content-Length 也不发 Transfer-Encoding 并保持连接，
/// 若按「读到关闭」处理会一直等到读超时——write / resize / kill 全部报错。
fn status_has_no_body(status_line: &str) -> bool {
    let Some(code) = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse::<u16>().ok())
    else {
        return false;
    };
    (100..200).contains(&code) || code == 204 || code == 304
}

fn parse_response_head(head: &str) -> ResponseHead {
    let mut lines = head.lines();
    let status_line = lines.next().unwrap_or_default();
    let no_body = status_has_no_body(status_line);
    let mut framing = if no_body {
        BodyFraming::ContentLength(0)
    } else {
        BodyFraming::UntilClose
    };
    let mut connection_close = false;
    for line in lines {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        let value = value.trim();
        if name.eq_ignore_ascii_case("content-length") {
            if let Ok(length) = value.parse::<usize>() {
                if !no_body {
                    framing = BodyFraming::ContentLength(length);
                }
            }
        } else if name.eq_ignore_ascii_case("transfer-encoding")
            && value.to_ascii_lowercase().contains("chunked")
        {
            if !no_body {
                framing = BodyFraming::Chunked;
            }
        } else if name.eq_ignore_ascii_case("connection") && value.eq_ignore_ascii_case("close") {
            connection_close = true;
        }
    }
    ResponseHead {
        framing,
        connection_close,
    }
}

pub(super) fn find_crlf(buffer: &[u8], pattern: &[u8]) -> Option<usize> {
    buffer
        .windows(pattern.len())
        .position(|window| window == pattern)
}

/// 读到响应头结束；返回已读字节与头部长度（其后可能已带上一段 body）。
fn read_header_block(stream: &mut TcpStream) -> Result<(Vec<u8>, usize), ExchangeError> {
    let mut bytes = Vec::new();
    let mut chunk = [0_u8; 4096];
    let header_end = loop {
        if let Some(index) = find_crlf(&bytes, b"\r\n\r\n") {
            break index + 4;
        }
        match stream.read(&mut chunk) {
            Ok(0) if bytes.is_empty() => {
                return Err(ExchangeError::Stale(AppError::from(
                    "daemon closed the connection before responding",
                )));
            }
            Ok(0) => {
                return Err(ExchangeError::Io(AppError::from(
                    "invalid daemon HTTP response: truncated headers",
                )));
            }
            Ok(n) => bytes.extend_from_slice(&chunk[..n]),
            Err(error)
                if bytes.is_empty()
                    && matches!(
                        error.kind(),
                        ErrorKind::ConnectionReset | ErrorKind::ConnectionAborted
                    ) =>
            {
                return Err(ExchangeError::Stale(AppError::from(error)));
            }
            Err(error) => return Err(ExchangeError::Io(AppError::from(error))),
        }
    };
    Ok((bytes, header_end))
}

/// 按定界读完 body；返回 body 与连接是否可复用。
fn read_body(
    stream: &mut TcpStream,
    parsed: &ResponseHead,
    mut body: Vec<u8>,
) -> Result<(Vec<u8>, bool), ExchangeError> {
    let mut chunk = [0_u8; 4096];
    let reusable = match parsed.framing {
        BodyFraming::ContentLength(length) => {
            while body.len() < length {
                match stream.read(&mut chunk) {
                    Ok(0) => {
                        return Err(ExchangeError::Io(AppError::from(
                            "invalid daemon HTTP response: truncated body",
                        )))
                    }
                    Ok(n) => body.extend_from_slice(&chunk[..n]),
                    Err(error) => return Err(ExchangeError::Io(AppError::from(error))),
                }
            }
            body.truncate(length);
            !parsed.connection_close
        }
        BodyFraming::Chunked => {
            body = decode_chunked_body(stream, body).map_err(ExchangeError::Io)?;
            !parsed.connection_close
        }
        BodyFraming::UntilClose => {
            loop {
                match stream.read(&mut chunk) {
                    Ok(0) => break,
                    Ok(n) => body.extend_from_slice(&chunk[..n]),
                    Err(error)
                        if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut)
                            && !body.is_empty() =>
                    {
                        break;
                    }
                    Err(error) => return Err(ExchangeError::Io(AppError::from(error))),
                }
            }
            false
        }
    };
    Ok((body, reusable))
}

/// 发请求并按 HTTP/1.1 定界读完一个响应，不依赖对端关闭连接。
pub(super) fn exchange_http(
    stream: &mut TcpStream,
    request: &[u8],
) -> Result<HttpExchange, ExchangeError> {
    if let Err(error) = stream.write_all(request) {
        return Err(ExchangeError::Stale(AppError::from(error)));
    }

    // 1. 读到头部结束。
    let (mut bytes, header_end) = read_header_block(stream)?;
    let head = String::from_utf8_lossy(&bytes[..header_end]).into_owned();
    let parsed = parse_response_head(&head);
    let body = bytes.split_off(header_end);

    // 2. 按定界读 body。
    let (body, reusable) = read_body(stream, &parsed, body)?;

    let mut response = head;
    response.push_str(
        &String::from_utf8(body)
            .map_err(|error| ExchangeError::Io(AppError::from(error.to_string())))?,
    );
    Ok(HttpExchange { response, reusable })
}

/// 解码 chunked body；`buffered` 是读头部时顺带读进来的 body 前缀。
fn decode_chunked_body(stream: &mut TcpStream, mut buffered: Vec<u8>) -> AppResult<Vec<u8>> {
    let mut decoded = Vec::new();
    let mut chunk = [0_u8; 4096];
    // 保证缓冲里至少有 `needed` 字节，否则继续读。
    let mut fill = |buffered: &mut Vec<u8>, needed: usize| -> AppResult<()> {
        while buffered.len() < needed {
            match stream.read(&mut chunk) {
                Ok(0) => {
                    return Err(AppError::from(
                        "invalid daemon HTTP response: truncated chunked body",
                    ))
                }
                Ok(n) => buffered.extend_from_slice(&chunk[..n]),
                Err(error) => return Err(AppError::from(error)),
            }
        }
        Ok(())
    };
    loop {
        // chunk-size 行
        let line_end = loop {
            if let Some(index) = find_crlf(&buffered, b"\r\n") {
                break index;
            }
            let needed = buffered.len() + 1;
            fill(&mut buffered, needed)?;
        };
        let size_text = String::from_utf8_lossy(&buffered[..line_end]).into_owned();
        let size_hex = size_text.split(';').next().unwrap_or("").trim();
        let size = usize::from_str_radix(size_hex, 16).map_err(|_| {
            AppError::from(format!(
                "invalid daemon HTTP response: bad chunk size {size_hex:?}"
            ))
        })?;
        buffered.drain(..line_end + 2);
        if size == 0 {
            // 可选 trailer 直到空行。
            loop {
                fill(&mut buffered, 2)?;
                if buffered.starts_with(b"\r\n") {
                    break;
                }
                let line_end = loop {
                    if let Some(index) = find_crlf(&buffered, b"\r\n") {
                        break index;
                    }
                    let needed = buffered.len() + 1;
                    fill(&mut buffered, needed)?;
                };
                buffered.drain(..line_end + 2);
            }
            return Ok(decoded);
        }
        fill(&mut buffered, size + 2)?;
        decoded.extend_from_slice(&buffered[..size]);
        buffered.drain(..size + 2);
    }
}
