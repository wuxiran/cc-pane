//! 请求收发：keep-alive 连接池与只对只读请求生效的重试。

use super::*;

/// 空闲 keep-alive 连接池上限。daemon 请求是突发的短调用，几条就够；多了只是占 fd。
const POOL_MAX_IDLE: usize = 4;

impl TerminalDaemonClient {
    pub(super) fn get_json<T>(&self, path: &str, authorize: bool) -> AppResult<T>
    where
        T: for<'de> Deserialize<'de>,
    {
        let response = self.request("GET", path, authorize, None)?;
        parse_json_response(&response)
    }

    pub(super) fn post_empty<B>(&self, path: &str, authorize: bool, body: &B) -> AppResult<()>
    where
        B: Serialize,
    {
        let body =
            serde_json::to_string(body).map_err(|error| AppError::from(error.to_string()))?;
        self.request_empty("POST", path, authorize, Some(&body))
    }

    pub(super) fn request_empty(
        &self,
        method: &str,
        path: &str,
        authorize: bool,
        body: Option<&str>,
    ) -> AppResult<()> {
        let response = self.request(method, path, authorize, body)?;
        let (status, body) = split_http_response(&response)?;
        if !(200..300).contains(&status) {
            return Err(daemon_http_error(status, body));
        }
        Ok(())
    }

    pub(super) fn request(
        &self,
        method: &str,
        path: &str,
        authorize: bool,
        body: Option<&str>,
    ) -> AppResult<String> {
        self.request_with_timeout(method, path, authorize, body, self.timeout)
    }

    fn render_request(
        &self,
        method: &str,
        path: &str,
        authorize: bool,
        body: Option<&str>,
    ) -> String {
        let mut request = format!(
            "{method} {path} HTTP/1.1\r\nHost: {}\r\nAccept: application/json\r\n",
            self.addr
        );
        if authorize {
            request.push_str(&format!("Authorization: Bearer {}\r\n", self.token));
            // 声明实例身份，供 daemon 的写权限租约裁决（docs/61 阶段 2）。
            // 老 daemon 忽略这个头；新 daemon 在无租约时也放行，双向兼容。
            request.push_str(&format!("X-CC-Panes-Instance: {}\r\n", self.instance_id));
        }
        if let Some(body) = body {
            request.push_str("Content-Type: application/json\r\n");
            request.push_str(&format!("Content-Length: {}\r\n", body.len()));
        }
        request.push_str("\r\n");
        if let Some(body) = body {
            request.push_str(body);
        }
        request
    }

    /// 发起请求，read 阶段使用指定超时（create/kill 等 daemon 侧慢操作需要放宽）。
    /// connect / write 始终用短超时 `self.timeout`——连不上本机 daemon 就该 fail-fast。
    ///
    /// 优先复用池中的 keep-alive 连接；失联后只自动重试 GET/HEAD。
    /// 没收到响应不代表请求未执行，写入/提交等操作不能据此重放。
    pub(super) fn request_with_timeout(
        &self,
        method: &str,
        path: &str,
        authorize: bool,
        body: Option<&str>,
        read_timeout: Duration,
    ) -> AppResult<String> {
        let addr: SocketAddr = self
            .addr
            .parse()
            .map_err(|error| AppError::from(format!("invalid daemon addr: {error}")))?;

        let request = self.render_request(method, path, authorize, body);

        let mut pooled = self.take_idle_connection();
        loop {
            let reused = pooled.is_some();
            let mut stream = match pooled.take() {
                Some(stream) => stream,
                None => TcpStream::connect_timeout(&addr, self.timeout).map_err(AppError::from)?,
            };
            stream
                .set_read_timeout(Some(read_timeout))
                .map_err(AppError::from)?;
            stream
                .set_write_timeout(Some(self.timeout))
                .map_err(AppError::from)?;

            match exchange_http(&mut stream, request.as_bytes()) {
                Ok(HttpExchange { response, reusable }) => {
                    if reusable {
                        self.return_idle_connection(stream);
                    }
                    return Ok(response);
                }
                // Even EOF before response headers can follow a successful PTY write.
                // Only read-only requests are safe to repeat without a daemon request ID.
                Err(ExchangeError::Stale(_)) if reused && matches!(method, "GET" | "HEAD") => {
                    continue;
                }
                Err(ExchangeError::Stale(error)) | Err(ExchangeError::Io(error)) => {
                    if !matches!(method, "GET" | "HEAD") {
                        return Err(AppError::coded(
                            "DAEMON_REQUEST_OUTCOME_UNKNOWN",
                            format!(
                                "The daemon request may already have been applied; its outcome is unknown and it was not retried. Check the session before sending it again. Transport error: {error}"
                            ),
                        ));
                    }
                    return Err(error);
                }
            }
        }
    }

    fn take_idle_connection(&self) -> Option<TcpStream> {
        self.pool
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .pop()
    }

    fn return_idle_connection(&self, stream: TcpStream) {
        let mut pool = self
            .pool
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if pool.len() < POOL_MAX_IDLE {
            pool.push(stream);
        }
    }

    #[cfg(test)]
    pub(super) fn idle_connections(&self) -> usize {
        self.pool
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .len()
    }
}
