import Foundation

enum APIError: LocalizedError, Sendable {
    case network(String)
    case unauthorized
    /// 带设备令牌却被拒（令牌已吊销 / 过期）。
    case tokenRejected
    case forbidden(String)
    case http(Int, String)
    case decoding(String)
    /// 登录接口 401：账号或密码不对（不是「会话过期」）。
    case invalidCredentials

    var errorDescription: String? {
        switch self {
        case .network(let m): "网络请求失败：\(m)"
        case .unauthorized: "会话已过期，请重新登录"
        case .tokenRejected: "令牌失效，请重新配对"
        case .forbidden(let m): m.isEmpty ? "访问被拒绝" : m
        case .http(let code, let m): m.isEmpty ? "HTTP \(code)" : m
        case .decoding(let m): "响应解析失败：\(m)"
        case .invalidCredentials: "用户名或密码错误"
        }
    }

    var isNetwork: Bool { if case .network = self { true } else { false } }
}

/// 单个服务器的 REST 客户端。鉴权二选一：配对得到的设备令牌（REST `Authorization: Bearer`，
/// WS `?token=`，docs/111），或 Cookie（ccp_web_session，按域名隔离，WS 握手时手动带上）。
final class APIClient: Sendable {
    let baseURL: URL
    let cookies: HTTPCookieStorage
    /// `ccp_dev_…` 设备令牌；nil = 走 Cookie / 免登录。
    let token: String?
    private let session: URLSession
    /// 后台批量请求（离线同步、额度）用的另一组连接：每台电脑同时最多 4 条连接，
    /// 混在一起时下载大快照会让点开会话、检查在线状态的请求排队甚至超时。
    private let bulkSession: URLSession
    /// 在 `APIClient.$isBulk.withValue(true) { … }` 里发的请求走后台那组。
    @TaskLocal static var isBulk = false
    private let onTokenRejected: (@Sendable () -> Void)?

    /// `protocolClasses`：测试注入 URLProtocol 桩（自建 URLSession 不吃 URLProtocol.registerClass）。
    init(baseURL: URL, token: String? = nil, protocolClasses: [AnyClass]? = nil,
         onTokenRejected: (@Sendable () -> Void)? = nil) {
        self.baseURL = baseURL
        self.token = token
        self.onTokenRejected = onTokenRejected
        cookies = HTTPCookieStorage.shared
        let config = URLSessionConfiguration.default
        config.httpCookieStorage = cookies
        config.httpShouldSetCookies = true
        config.timeoutIntervalForRequest = 15
        config.waitsForConnectivity = false
        DirectRoute.configure(config, for: baseURL)
        if let protocolClasses { config.protocolClasses = protocolClasses }
        session = URLSession(configuration: config)
        config.httpMaximumConnectionsPerHost = 2
        config.networkServiceType = .background
        bulkSession = URLSession(configuration: config)
    }

    // MARK: - Auth

    func authStatus() async throws -> AuthStatus {
        try await get("/api/auth/status")
    }

    /// 设备信息（名称 / 版本）；需鉴权。
    func deviceInfo() async throws -> DeviceInfo { try await get("/api/device/info") }

    func login(username: String, password: String) async throws {
        struct Body: Encodable { let username: String; let password: String }
        do {
            let _: EmptyResponse = try await send("POST", "/api/auth/login", body: Body(username: username, password: password))
        } catch APIError.unauthorized, APIError.tokenRejected {
            // 登录接口的 401 = 凭据错误，不是会话过期
            throw APIError.invalidCredentials
        }
    }

    // MARK: - Sessions

    func sessions() async throws -> [SessionInfo] { try await get("/api/sessions") }

    func launchHistory(limit: Int = 300) async throws -> [LaunchRecord] {
        try await get("/api/launch-history", query: [URLQueryItem(name: "limit", value: String(limit))])
    }

    /// 按 PTY 会话 id 查启动记录（复制恢复命令 / 会话信息时补续接 id 与目录）；没有时为 nil。
    func launchRecord(ptySessionId: String) async throws -> LaunchRecord? {
        try await get("/api/launch-history/by-pty", query: [URLQueryItem(name: "ptySessionId", value: ptySessionId)])
    }

    /// 上传图片附件，返回它在电脑上的绝对路径（存进桌面粘贴图片同一目录）。
    /// 旧版电脑端没有这个接口 → `APIError.http(404, …)`。
    func uploadImage(_ data: Data) async throws -> String {
        struct Body: Encodable { var dataBase64: String }
        struct Saved: Decodable { var path: String }
        let saved: Saved = try await send("POST", "/api/attachments/image",
                                          body: Body(dataBase64: data.base64EncodedString()))
        return saved.path
    }

    /// 上传任意文件，返回它在电脑上的绝对路径（`~/.cc-panes/uploads/`，文件名已去掉空格等特殊字符）。
    func uploadFile(_ data: Data, fileName: String) async throws -> String {
        struct Body: Encodable { var dataBase64: String; var fileName: String }
        struct Saved: Decodable { var path: String }
        let saved: Saved = try await send("POST", "/api/attachments/file",
                                          body: Body(dataBase64: data.base64EncodedString(), fileName: fileName))
        return saved.path
    }

    /// 对话记录一页（最近 `limit` 条；`before` = 上一页给的 nextBeforeMessageId，往前翻）。
    func agentTranscript(cliTool: String, resumeId: String, cwd: String?, limit: Int,
                         before: String?) async throws -> TranscriptPage {
        struct Body: Encodable {
            var cliTool: String
            var resumeSessionId: String
            var cwd: String?
            var limit: Int
            var beforeMessageId: String?
        }
        return try await send("POST", "/api/agent-transcript",
                              body: Body(cliTool: cliTool, resumeSessionId: resumeId, cwd: cwd,
                                         limit: limit, beforeMessageId: before))
    }

    func workspaces() async throws -> [Workspace] { try await get("/api/workspaces") }

    /// 电脑前端布局快照；桌面从未落库时后端返回 null → nil。
    func layoutSnapshot(profileId: String) async throws -> LayoutSnapshot? {
        try await get("/api/layout-snapshot/\(profileId)")
    }

    /// 最近 N 行纯文本输出（ANSI 已剥离，卡片预览用）。
    func sessionOutput(_ id: String, lines: Int = 2) async throws -> [String] {
        struct Output: Decodable { var lines: [String]? }
        let output: Output? = try await get("/api/sessions/\(id)/output",
                                            query: [URLQueryItem(name: "lines", value: String(lines))])
        return output?.lines ?? []
    }

    /// `maxDelta`：只要 delta 最后这么多 UTF-16 码元（新版电脑端在服务端截，旧版忽略该参数，由调用方本地截）。
    /// `since`：手机已同步到的位置，还接得上时服务端只回其后的增量（回显 `sinceSeq`）。
    func recoverySnapshot(_ id: String, maxDelta: Int? = nil, since: TerminalResumePoint? = nil) async throws -> RecoverySnapshot? {
        var query: [URLQueryItem] = []
        if let maxDelta { query.append(URLQueryItem(name: "maxDelta", value: String(maxDelta))) }
        if let since {
            query.append(URLQueryItem(name: "sinceSeq", value: String(since.seq)))
            query.append(URLQueryItem(name: "epoch", value: since.epoch))
        }
        return try await get("/api/sessions/\(id)/recovery-snapshot", query: query)
    }

    func replaySnapshot(_ id: String) async throws -> ReplaySnapshot? {
        try await get("/api/sessions/\(id)/snapshot")
    }

    /// 新建会话；返回 sessionId。cliTool=none 时为纯终端。
    /// resumeId 非空时恢复该 CLI 历史对话。
    /// projectPath = 会话 cwd（工作空间启动时是工作空间路径）；workspacePath 与桌面一样带上工作空间根。
    func createSession(projectPath: String, workspaceName: String?, workspacePath: String? = nil, cliTool: CliTool,
                       resumeId: String? = nil, launchProfileId: String? = nil,
                       cols: Int, rows: Int) async throws -> CreatedSession {
        struct Body: Encodable {
            let projectPath: String; let workspaceName: String?; let workspacePath: String?
            let cliTool: String; let launchClaude: Bool
            let resumeId: String?
            let cols: Int; let rows: Int
            /// 启动记录 id：服务端据此落 launch_history（会话 → CLI / resume id），电脑端启动历史据此恢复会话。
            let launchId: String
            let launchProfileId: String?
        }
        let launchId = "ios-\(UUID().uuidString.lowercased())"
        // 与桌面同序：先登记启动记录再建会话，服务端建完即可把 PTY 绑上这一行（不走 1s 重试兜底）。
        await addLaunchRecord(launchId: launchId, projectPath: projectPath,
                              workspaceName: workspaceName, cliTool: cliTool, launchProfileId: launchProfileId)
        let body = Body(projectPath: projectPath, workspaceName: workspaceName, workspacePath: workspacePath,
                        cliTool: cliTool.rawValue, launchClaude: cliTool != .none,
                        resumeId: resumeId, cols: cols, rows: rows, launchId: launchId,
                        launchProfileId: launchProfileId)
        return try await send("POST", "/api/sessions", body: body)
    }

    /// 这个 CLI 对话在电脑上是否已有终端在跑（不论有没有桌面标签）；有就是它的 sessionId。
    /// 旧版电脑端没有这个接口 → `APIError.http(404, …)`，调用方退回本地判断。
    func liveSessionForResume(cliTool: CliTool, resumeId: String) async throws -> String? {
        struct Found: Decodable { var sessionId: String? }
        let found: Found = try await get("/api/sessions/live-by-resume", query: [
            URLQueryItem(name: "cliTool", value: cliTool.rawValue),
            URLQueryItem(name: "resumeId", value: resumeId),
        ])
        return found.sessionId.flatMap(nonEmpty)
    }

    func killSession(_ id: String) async throws {
        let _: EmptyResponse = try await send("DELETE", "/api/sessions/\(id)", body: Optional<EmptyBody>.none)
    }

    // MARK: - WebSocket

    /// /ws/{id} 的握手请求。
    func terminalSocketRequest(sessionId: String) -> URLRequest {
        webSocketRequest(path: "/ws/\(sessionId)")
    }

    /// WS 请求的空闲超时。URLRequest.timeoutInterval 在 WS 上是「多久没有数据就断」，
    /// 不能沿用 REST 的 10~15s（安静的终端会被掐）；握手超时另由 WebSocketKeepAlive 的看门狗负责，
    /// 判活靠 25s 心跳，所以这里只需比心跳间隔宽裕。
    static let webSocketIdleTimeout: TimeInterval = 120

    /// WS 握手请求：ws(s) 地址；有设备令牌时追加 `?token=`（服务端只对 /ws/ 路径认查询参数），
    /// 否则带 Cookie 头（URLSession 不会给 ws:// 自动带 cookie）。
    func webSocketRequest(path: String, query: [URLQueryItem] = []) -> URLRequest {
        var components = URLComponents(url: baseURL, resolvingAgainstBaseURL: false)!
        components.scheme = baseURL.scheme == "https" ? "wss" : "ws"
        // 保留 baseURL 的路径前缀（反向代理挂在 /ccpanes 下时 WS 也要走 /ccpanes/ws/…）
        let prefix = components.path.hasSuffix("/") ? String(components.path.dropLast()) : components.path
        components.path = prefix + path
        var items = query
        if let token { items.append(URLQueryItem(name: "token", value: token)) }
        components.queryItems = items.isEmpty ? nil : items
        // `+` 在查询里可能被当空格：令牌只含 [A-Za-z0-9_-]，这里仅防御性编码。
        components.percentEncodedQuery = components.percentEncodedQuery?.replacingOccurrences(of: "+", with: "%2B")
        var request = URLRequest(url: components.url!)
        request.timeoutInterval = Self.webSocketIdleTimeout
        if token == nil {
            let header = HTTPCookie.requestHeaderFields(with: cookies.cookies(for: baseURL) ?? [])
            for (key, value) in header { request.setValue(value, forHTTPHeaderField: key) }
        }
        return request
    }

    /// REST 请求加鉴权头。
    func authorize(_ request: inout URLRequest) {
        if let token { request.setValue("Bearer \(token)", forHTTPHeaderField: "Authorization") }
    }

    /// 401 的统一出口：带令牌 = 令牌失效（通知上层回到配对），否则 = 登录过期。
    func unauthorizedError() -> APIError {
        guard token != nil else { return .unauthorized }
        onTokenRejected?()
        return .tokenRejected
    }

    // MARK: - Plumbing

    private struct EmptyBody: Encodable {}
    private struct EmptyResponse: Decodable {}

    func get<T: Decodable>(_ path: String, query: [URLQueryItem] = []) async throws -> T {
        try await send("GET", path, query: query, body: Optional<EmptyBody>.none)
    }

    /// 只负责发请求：401 与网络错误在这里统一抛出，其余状态码原样交回（需要看错误体 `code` 的接口用它）。
    func exchange<B: Encodable>(_ method: String, _ path: String, query: [URLQueryItem] = [], body: B?) async throws -> (status: Int, data: Data) {
        var components = URLComponents(url: baseURL.appending(path: path), resolvingAgainstBaseURL: false)!
        if !query.isEmpty { components.queryItems = query }
        var request = URLRequest(url: components.url!)
        request.httpMethod = method
        authorize(&request)
        if let body {
            request.setValue("application/json", forHTTPHeaderField: "Content-Type")
            request.httpBody = try JSONEncoder().encode(body)
        }
        let data: Data
        let response: URLResponse
        do {
            (data, response) = try await (Self.isBulk ? bulkSession : session).data(for: request)
        } catch {
            throw APIError.network(error.localizedDescription)
        }
        let status = (response as? HTTPURLResponse)?.statusCode ?? 0
        if status == 401 { throw unauthorizedError() }
        return (status, data)
    }

    func send<T: Decodable, B: Encodable>(_ method: String, _ path: String, query: [URLQueryItem] = [], body: B?) async throws -> T {
        let (status, data) = try await exchange(method, path, query: query, body: body)
        switch status {
        case 200..<300: break
        case 403: throw APIError.forbidden(Self.message(from: data))
        default: throw APIError.http(status, Self.message(from: data))
        }
        if T.self == EmptyResponse.self { return EmptyResponse() as! T }
        // 后端对「无快照」等返回 JSON null；Optional<T> 解码直接得到 nil。
        do {
            return try JSONDecoder().decode(T.self, from: data.isEmpty ? Data("null".utf8) : data)
        } catch {
            throw APIError.decoding(String(describing: error))
        }
    }

    private static func message(from data: Data) -> String {
        if let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
           let m = obj["message"] as? String { return m }
        return String(data: data, encoding: .utf8) ?? ""
    }
}
