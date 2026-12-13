//! Orchestrator CORS 的本地 Origin 判定。
//!
//! 早期用前缀匹配（`starts_with("http://localhost")`），会放行
//! `http://localhost.evil.com`、`http://localhost@evil.com`、`http://127.0.0.1.nip.io`
//! 之类的外部站点。这里改为精确解析：`scheme://host[:port]`，不允许路径、
//! userinfo、query。
//!
//! 允许：
//! - scheme 为 `http` / `https`，host 精确为 `localhost`、`127.0.0.1`、`[::1]`
//!   （IPv6 回环同属本机，一并放行），端口可选（1–65535 的十进制）；
//! - `http(s)://tauri.localhost`（Windows WebView2 下 Tauri 2 的应用 Origin，
//!   不带端口；`.localhost` 按 RFC 6761 只解析到本机）；
//! - `tauri://localhost`（macOS / Linux 下的应用 Origin）。

/// Origin 是否为本机来源。
pub(crate) fn is_allowed_local_origin(origin: &[u8]) -> bool {
    let Ok(origin) = std::str::from_utf8(origin) else {
        return false;
    };
    if origin == "tauri://localhost" {
        return true;
    }
    let rest = if let Some(rest) = origin.strip_prefix("http://") {
        rest
    } else if let Some(rest) = origin.strip_prefix("https://") {
        rest
    } else {
        return false;
    };
    if rest == "tauri.localhost" {
        return true;
    }
    let (host, port) = split_host_port(rest);
    if !matches!(host, "localhost" | "127.0.0.1" | "[::1]") {
        return false;
    }
    match port {
        None => true,
        Some(port) => is_valid_port(port),
    }
}

/// 拆出 host 与可选端口；IPv6 字面量带方括号。
fn split_host_port(authority: &str) -> (&str, Option<&str>) {
    if authority.starts_with('[') {
        return match authority.find(']') {
            Some(end) => {
                let (host, tail) = authority.split_at(end + 1);
                match tail.strip_prefix(':') {
                    Some(port) => (host, Some(port)),
                    // `]` 之后既不是端口也不是结尾：让 host 比较失败。
                    None if tail.is_empty() => (host, None),
                    None => (authority, None),
                }
            }
            None => (authority, None),
        };
    }
    match authority.split_once(':') {
        Some((host, port)) => (host, Some(port)),
        None => (authority, None),
    }
}

fn is_valid_port(port: &str) -> bool {
    !port.is_empty()
        && port.len() <= 5
        && port.bytes().all(|b| b.is_ascii_digit())
        && port.parse::<u32>().is_ok_and(|p| (1..=65535).contains(&p))
}

#[cfg(test)]
mod tests {
    use super::is_allowed_local_origin;

    #[test]
    fn accepts_local_origins() {
        for origin in [
            "http://localhost",
            "https://localhost",
            "http://localhost:14200",
            "https://localhost:443",
            "http://127.0.0.1",
            "http://127.0.0.1:5173",
            "https://127.0.0.1:65535",
            "http://[::1]",
            "http://[::1]:8080",
            "tauri://localhost",
            "http://tauri.localhost",
            "https://tauri.localhost",
        ] {
            assert!(is_allowed_local_origin(origin.as_bytes()), "{origin}");
        }
    }

    #[test]
    fn rejects_lookalike_and_malformed_origins() {
        for origin in [
            "http://localhost.evil.com",
            "http://localhost.evil.com:80",
            "http://localhost@evil.com",
            "http://localhost:80@evil.com",
            "http://127.0.0.1.nip.io",
            "http://127.0.0.1@evil.com",
            "http://localhost/",
            "http://localhost/path",
            "http://localhost:",
            "http://localhost:0",
            "http://localhost:65536",
            "http://localhost:123456",
            "http://localhost:80a",
            "http://localhost:+80",
            "http://[::1].evil.com",
            "http://[::1]x",
            "http://[::2]",
            "http://tauri.localhost:1234",
            "http://evil.tauri.localhost",
            "ftp://localhost",
            "tauri://localhost.evil.com",
            "tauri://evil.com",
            "null",
            "",
            "https://evil.com",
        ] {
            assert!(!is_allowed_local_origin(origin.as_bytes()), "{origin}");
        }
    }

    #[test]
    fn rejects_non_utf8() {
        assert!(!is_allowed_local_origin(b"http://localhost\xff"));
    }
}
