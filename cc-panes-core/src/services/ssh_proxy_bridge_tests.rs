use super::*;
use std::net::SocketAddr;

const SENTINEL: &[u8] = b"tunnel-open";
const TEST_TIMEOUT: Duration = Duration::from_secs(5);

fn proxy(kind: SshProxyKind, address: SocketAddr, username: Option<&str>) -> SshProxyConfig {
    SshProxyConfig {
        kind,
        host: address.ip().to_string(),
        port: address.port(),
        username: username.map(str::to_string),
    }
}

/// 启一个单连接 mock 服务器，返回监听地址与 handle。
fn spawn_mock_server(
    handler: impl FnOnce(TcpStream) + Send + 'static,
) -> (SocketAddr, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock server");
    let address = listener.local_addr().expect("mock address");
    let handle = thread::spawn(move || {
        let (stream, _) = listener.accept().expect("mock accept");
        stream
            .set_read_timeout(Some(TEST_TIMEOUT))
            .expect("mock read timeout");
        handler(stream);
    });
    (address, handle)
}

/// 读 SOCKS5 连接请求里的目标地址，回 (kind, host, port)。
fn read_socks5_request(stream: &mut TcpStream) -> (u8, String, u16) {
    let mut header = [0_u8; 4];
    stream.read_exact(&mut header).expect("socks header");
    assert_eq!(header[0], SOCKS5_VERSION);
    assert_eq!(header[1], SOCKS5_CMD_CONNECT);
    let (host, port) = match header[3] {
        SOCKS5_ATYP_IPV4 => {
            let mut octets = [0_u8; 4];
            stream.read_exact(&mut octets).expect("ipv4");
            (IpAddr::V4(octets.into()).to_string(), read_u16(stream))
        }
        SOCKS5_ATYP_IPV6 => {
            let mut octets = [0_u8; 16];
            stream.read_exact(&mut octets).expect("ipv6");
            (IpAddr::V6(octets.into()).to_string(), read_u16(stream))
        }
        SOCKS5_ATYP_DOMAIN => {
            let mut length = [0_u8; 1];
            stream.read_exact(&mut length).expect("domain len");
            let mut name = vec![0_u8; usize::from(length[0])];
            stream.read_exact(&mut name).expect("domain");
            (
                String::from_utf8(name).expect("utf8 domain"),
                read_u16(stream),
            )
        }
        other => panic!("unexpected atyp {other:#04x}"),
    };
    (header[3], host, port)
}

fn read_u16(stream: &mut TcpStream) -> u16 {
    let mut port = [0_u8; 2];
    stream.read_exact(&mut port).expect("port");
    u16::from_be_bytes(port)
}

/// 读 SOCKS5 greeting，回选中的认证方式。返回客户端提供的方法集合。
fn read_socks5_greeting(stream: &mut TcpStream) -> Vec<u8> {
    let mut head = [0_u8; 2];
    stream.read_exact(&mut head).expect("greeting head");
    assert_eq!(head[0], SOCKS5_VERSION);
    let mut methods = vec![0_u8; usize::from(head[1])];
    stream.read_exact(&mut methods).expect("greeting methods");
    methods
}

fn send_socks5_bound_address(stream: &mut TcpStream) {
    // 0x05 0x00 0x00 0x01 + 127.0.0.1 + port:0 —— 成功并带 IPv4 绑定地址。
    stream
        .write_all(&[SOCKS5_VERSION, SOCKS5_REPLY_SUCCESS, 0x00, SOCKS5_ATYP_IPV4])
        .expect("reply header");
    stream
        .write_all(&[127, 0, 0, 1, 0x00, 0x00])
        .expect("reply bound");
}

#[test]
fn socks5_tunnel_without_auth_reaches_target() {
    let (address, server) = spawn_mock_server(|mut stream| {
        let methods = read_socks5_greeting(&mut stream);
        assert_eq!(
            methods,
            vec![SOCKS5_AUTH_NONE],
            "no-auth client offers only NONE"
        );
        stream
            .write_all(&[SOCKS5_VERSION, SOCKS5_AUTH_NONE])
            .expect("method choice");
        let (atyp, host, port) = read_socks5_request(&mut stream);
        assert_eq!(atyp, SOCKS5_ATYP_DOMAIN);
        assert_eq!((host.as_str(), port), ("target.example", 2222));
        send_socks5_bound_address(&mut stream);
        stream.write_all(SENTINEL).expect("sentinel");
        stream.flush().ok();
    });

    let config = proxy(SshProxyKind::Socks5, address, None);
    let mut tunnel =
        open_proxy_tunnel(&config, "target.example", 2222, None).expect("tunnel opens");
    tunnel
        .set_read_timeout(Some(TEST_TIMEOUT))
        .expect("timeout");
    let mut received = [0_u8; SENTINEL.len()];
    tunnel.read_exact(&mut received).expect("read sentinel");
    assert_eq!(&received, SENTINEL, "tunnel carries bytes end to end");
    server.join().expect("mock server ok");
}

#[test]
fn socks5_authenticates_with_stored_credentials() {
    let (address, server) = spawn_mock_server(|mut stream| {
        let methods = read_socks5_greeting(&mut stream);
        assert!(
            methods.contains(&SOCKS5_AUTH_PASSWORD),
            "credentials client offers PASSWORD"
        );
        stream
            .write_all(&[SOCKS5_VERSION, SOCKS5_AUTH_PASSWORD])
            .expect("method choice");

        let mut version = [0_u8; 1];
        stream.read_exact(&mut version).expect("userpass ver");
        assert_eq!(version[0], SOCKS5_USERPASS_VERSION);
        let mut ulen = [0_u8; 1];
        stream.read_exact(&mut ulen).expect("ulen");
        let mut user = vec![0_u8; usize::from(ulen[0])];
        stream.read_exact(&mut user).expect("user");
        let mut plen = [0_u8; 1];
        stream.read_exact(&mut plen).expect("plen");
        let mut pass = vec![0_u8; usize::from(plen[0])];
        stream.read_exact(&mut pass).expect("pass");
        let ok = user == b"proxyuser" && pass == b"proxypass";
        stream
            .write_all(&[SOCKS5_USERPASS_VERSION, u8::from(!ok)])
            .expect("auth reply");
        if !ok {
            return;
        }
        let _ = read_socks5_request(&mut stream);
        send_socks5_bound_address(&mut stream);
        stream.write_all(SENTINEL).expect("sentinel");
        stream.flush().ok();
    });

    let config = proxy(SshProxyKind::Socks5, address, Some("proxyuser"));
    let mut tunnel =
        open_proxy_tunnel(&config, "10.0.0.7", 22, Some("proxypass")).expect("tunnel opens");
    tunnel
        .set_read_timeout(Some(TEST_TIMEOUT))
        .expect("timeout");
    let mut received = [0_u8; SENTINEL.len()];
    tunnel.read_exact(&mut received).expect("read sentinel");
    assert_eq!(&received, SENTINEL);
    server.join().expect("mock server ok");
}

#[test]
fn socks5_rejected_credentials_error_omits_the_secret() {
    let (address, server) = spawn_mock_server(|mut stream| {
        let _ = read_socks5_greeting(&mut stream);
        stream
            .write_all(&[SOCKS5_VERSION, SOCKS5_AUTH_PASSWORD])
            .expect("method choice");
        // 吃掉用户/口令子协商，直接回失败。
        let mut head = [0_u8; 2];
        stream.read_exact(&mut head).expect("ver+ulen");
        let mut user = vec![0_u8; usize::from(head[1])];
        stream.read_exact(&mut user).expect("user");
        let mut plen = [0_u8; 1];
        stream.read_exact(&mut plen).expect("plen");
        let mut pass = vec![0_u8; usize::from(plen[0])];
        stream.read_exact(&mut pass).expect("pass");
        stream
            .write_all(&[SOCKS5_USERPASS_VERSION, 0x01])
            .expect("auth fail");
        stream.flush().ok();
    });

    let config = proxy(SshProxyKind::Socks5, address, Some("proxyuser"));
    let secret = "super-secret-proxy-password";
    let error = open_proxy_tunnel(&config, "10.0.0.7", 22, Some(secret))
        .expect_err("rejected credentials must fail");
    let message = format!("{error:?}");
    assert!(
        message.contains("rejected the stored proxy credentials"),
        "error should explain the rejection: {message}"
    );
    assert!(
        !message.contains(secret),
        "proxy password must never appear in errors: {message}"
    );
    server.join().expect("mock server ok");
}

#[test]
fn socks5_connect_refusal_reports_reason() {
    let (address, server) = spawn_mock_server(|mut stream| {
        let _ = read_socks5_greeting(&mut stream);
        stream
            .write_all(&[SOCKS5_VERSION, SOCKS5_AUTH_NONE])
            .expect("method choice");
        let _ = read_socks5_request(&mut stream);
        stream
            .write_all(&[
                SOCKS5_VERSION,
                0x05,
                0x00,
                SOCKS5_ATYP_IPV4,
                0,
                0,
                0,
                0,
                0,
                0,
            ])
            .expect("refusal");
        stream.flush().ok();
    });

    let config = proxy(SshProxyKind::Socks5, address, None);
    let error = open_proxy_tunnel(&config, "blocked.example", 22, None)
        .expect_err("refused connect must fail");
    assert!(
        format!("{error:?}").contains("connection refused"),
        "error should surface the SOCKS5 reason: {error:?}"
    );
    server.join().expect("mock server ok");
}

#[test]
fn http_connect_sends_basic_auth_and_reaches_target() {
    let (address, server) = spawn_mock_server(|mut stream| {
        let response = read_http_response(&mut stream).expect("read request");
        let text = String::from_utf8_lossy(&response).to_string();
        // 主机名 authority 不加方括号（方括号只用于 IPv6 字面量）。
        assert!(
            text.starts_with("CONNECT target.example:2222 HTTP/1.1\r\n"),
            "CONNECT must use the host:port authority: {text:?}"
        );
        assert!(
            text.ends_with("Proxy-Connection: keep-alive\r\n\r\n"),
            "headers must terminate exactly at the blank line: {text:?}"
        );
        let token = text
            .lines()
            .find_map(|line| line.strip_prefix("Proxy-Authorization: Basic "))
            .expect("basic auth header present");
        let decoded = String::from_utf8(STANDARD.decode(token.trim()).expect("base64 token"))
            .expect("utf8 credentials");
        assert_eq!(decoded, "proxyuser:proxypass");
        stream
            .write_all(b"HTTP/1.1 200 Connection established\r\n\r\n")
            .expect("200 reply");
        stream.write_all(SENTINEL).expect("sentinel");
        stream.flush().ok();
    });

    let config = proxy(SshProxyKind::Http, address, Some("proxyuser"));
    let mut tunnel = open_proxy_tunnel(&config, "target.example", 2222, Some("proxypass"))
        .expect("tunnel opens");
    tunnel
        .set_read_timeout(Some(TEST_TIMEOUT))
        .expect("timeout");
    let mut received = [0_u8; SENTINEL.len()];
    tunnel.read_exact(&mut received).expect("read sentinel");
    assert_eq!(&received, SENTINEL);
    server.join().expect("mock server ok");
}

#[test]
fn http_connect_refusal_reports_status_and_omits_secret() {
    let (address, server) = spawn_mock_server(|mut stream| {
        let _ = read_http_response(&mut stream).expect("read request");
        stream
            .write_all(b"HTTP/1.1 503 Service Unavailable\r\n\r\n")
            .expect("503 reply");
        stream.flush().ok();
    });

    let config = proxy(SshProxyKind::Http, address, Some("proxyuser"));
    let secret = "another-secret-token";
    let error =
        open_proxy_tunnel(&config, "10.0.0.7", 22, Some(secret)).expect_err("503 must fail");
    let message = format!("{error:?}");
    assert!(
        message.contains("status 503"),
        "error should carry the HTTP status: {message}"
    );
    assert!(!message.contains(secret), "secret leaked: {message}");
    server.join().expect("mock server ok");
}

#[test]
fn append_socks5_address_encodes_each_family() {
    let mut ipv4 = Vec::new();
    append_socks5_address(&mut ipv4, "127.0.0.1").expect("ipv4");
    assert_eq!(
        ipv4,
        vec![SOCKS5_ATYP_IPV4, 127, 0, 0, 1],
        "IPv4 uses 4 raw octets"
    );

    let mut domain = Vec::new();
    append_socks5_address(&mut domain, "example.com").expect("domain");
    assert_eq!(domain[0], SOCKS5_ATYP_DOMAIN);
    assert_eq!(domain[1], 11, "length-prefixed hostname");
    assert_eq!(&domain[2..], b"example.com");

    // 方括号包裹的 IPv6 字面量要先剥括号再按 16 字节编码。
    let mut ipv6 = Vec::new();
    append_socks5_address(&mut ipv6, "[::1]").expect("ipv6");
    assert_eq!(ipv6[0], SOCKS5_ATYP_IPV6);
    assert_eq!(ipv6.len(), 17, "IPv6 uses 16 raw bytes plus the type byte");
    assert_eq!(ipv6[16], 1);
}

#[test]
fn parse_http_status_reads_the_numeric_code() {
    assert_eq!(
        parse_http_status(b"HTTP/1.1 200 Connection established\r\n\r\n").expect("200"),
        200
    );
    assert_eq!(
        parse_http_status(b"HTTP/1.0 407 Proxy Authentication Required\r\n\r\n").expect("407"),
        407
    );
    assert!(
        parse_http_status(b"").is_err(),
        "empty response is an error"
    );
    assert!(
        parse_http_status(b"HTTP/1.1 notanumber\r\n\r\n").is_err(),
        "non-numeric code is an error"
    );
}

#[test]
fn format_address_brackets_only_ipv6() {
    assert_eq!(format_address("example.com", 22), "example.com:22");
    assert_eq!(format_address("127.0.0.1", 2222), "127.0.0.1:2222");
    assert_eq!(format_address("::1", 22), "[::1]:22");
    assert_eq!(
        format_address("fe80::1", 22),
        "[fe80::1]:22",
        "IPv6 literal needs brackets for the CONNECT authority"
    );
}

/// 中继核心：双向搬运必须两个方向都通，且任一端 EOF 后线程干净退出。
#[test]
fn relay_pumps_bytes_both_directions_until_eof() {
    let (mut client_a, relay_a) = create_loopback_pair().expect("pair a");
    let (mut client_b, relay_b) = create_loopback_pair().expect("pair b");
    client_a
        .set_read_timeout(Some(TEST_TIMEOUT))
        .expect("timeout a");
    client_b
        .set_read_timeout(Some(TEST_TIMEOUT))
        .expect("timeout b");

    let pump = thread::spawn(move || {
        let mut relay_a = relay_a;
        let mut relay_b = relay_b;
        relay_a.set_nonblocking(true).expect("nb a");
        relay_b.set_nonblocking(true).expect("nb b");
        pump_bidirectional(&mut relay_a, &mut relay_b).expect("pump clean")
    });

    client_a.write_all(b"ping->").expect("write a");
    client_a.flush().ok();
    let mut buf = [0_u8; 6];
    client_b.read_exact(&mut buf).expect("read at b");
    assert_eq!(&buf, b"ping->", "a->b direction works");

    client_b.write_all(b"<-pong").expect("write b");
    client_b.flush().ok();
    client_a.read_exact(&mut buf).expect("read at a");
    assert_eq!(&buf, b"<-pong", "b->a direction works");

    drop(client_a);
    drop(client_b);
    pump.join().expect("relay exits on EOF without error");
}
