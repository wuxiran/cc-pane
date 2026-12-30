import Foundation

/// `/api/acp/*` REST 客户端。复用 APIClient 的服务器地址与鉴权（设备令牌 Bearer / Cookie），
/// 自带 URLSession 以便把 503/403 映射成 AcpError（APIClient 的 send 不对外）。
final class AcpClient: AcpService {
    private let api: APIClient
    private let session: URLSession

    init(api: APIClient) {
        self.api = api
        let config = URLSessionConfiguration.default
        config.httpCookieStorage = api.cookies
        config.httpShouldSetCookies = true
        config.timeoutIntervalForRequest = 20
        DirectRoute.configure(config, for: api.baseURL)
        session = URLSession(configuration: config)
    }

    func engines() async throws -> [AcpEngineInfo] { try await get("/api/acp/engines") }
    func chats() async throws -> [AcpChatSummary] { try await get("/api/acp/chats") }
    func history() async throws -> [AcpHistoryEntry] { try await get("/api/acp/history") }

    func create(engineId: String, cwd: String, resumeAcpSessionId: String?) async throws -> AcpChatSnapshot {
        var body: [String: JSONValue] = ["engineId": .string(engineId), "cwd": .string(cwd)]
        if let resumeAcpSessionId { body["resumeAcpSessionId"] = .string(resumeAcpSessionId) }
        let value: JSONValue = try await send("POST", "/api/acp/chats", body: .object(body))
        return AcpChatSnapshot.parseDetail(value).0
    }

    func create(engineId: String, cwd: String, launchProfileId: String?) async throws -> AcpChatSnapshot {
        var body: [String: JSONValue] = ["engineId": .string(engineId), "cwd": .string(cwd)]
        if let launchProfileId { body["launchProfileId"] = .string(launchProfileId) }
        let value: JSONValue = try await send("POST", "/api/acp/chats", body: .object(body))
        let snapshot = AcpChatSnapshot.parseDetail(value).0
        // 旧版电脑端不认这个参数，会悄悄用默认账号启动：停掉并说清楚
        if let launchProfileId, snapshot.launchProfileId != launchProfileId {
            if let chatId = snapshot.chatId { try? await stop(chatId: chatId) }
            throw AcpError.other("这台电脑的 CC-Panes 版本较旧，Agent 对话还不能指定运行配置。请更新电脑端，或选「不指定」。")
        }
        return snapshot
    }

    func detail(chatId: String) async throws -> (AcpChatSnapshot, Int?) {
        let value: JSONValue = try await get(chatPath(chatId))
        return AcpChatSnapshot.parseDetail(value)
    }

    func prompt(chatId: String, text: String, promptId: String) async throws {
        try await prompt(chatId: chatId, text: text, images: [], promptId: promptId)
    }

    func prompt(chatId: String, text: String, images: [PromptImage], promptId: String) async throws {
        try await sendPrompt(chatId: chatId, body: Self.promptBody(text: text, images: images, promptId: promptId))
    }

    func prompt(chatId: String, text: String, images: [PromptImage], promptId: String, context: String) async throws {
        try await sendPrompt(chatId: chatId,
                             body: Self.promptBody(text: text, images: images, promptId: promptId, context: context))
    }

    private func sendPrompt(chatId: String, body: JSONValue) async throws {
        // 兜底：服务端默认 2MB 上限超了是静默 413，发之前就拦下并说清楚（压缩层正常不会走到这里）
        let size = (try? Self.encode(body).count) ?? 0
        if size > PromptBudget.maxBodyBytes {
            let mb = String(format: "%.1f", Double(size) / 1_000_000)
            throw AcpError.other("消息约 \(mb) MB，超过单次 1.8 MB 上限，请减少图片")
        }
        try await post(chatId, "prompt", body)
    }

    /// 请求体编码：不转义「/」——base64 里约 1/64 是「/」，默认 `\/` 转义会让图片体积膨胀、越过预算估算。
    static func encode(_ body: JSONValue) throws -> Data {
        let encoder = JSONEncoder()
        encoder.outputFormatting = .withoutEscapingSlashes
        return try encoder.encode(body)
    }

    /// `{blocks, promptId}`：promptId 由客户端生成，服务端随 `user_prompt` 事件回带，用来抵消本地回显。
    /// 图片块在前、文本块在后（同桌面 `buildPromptBlocks`）；只有图片时不带空文本块。
    /// `context`：换引擎后的交接摘要，作为最前面的 text 块（桌面 submitReservedPrompt 同序）。
    static func promptBody(text: String, images: [PromptImage] = [], promptId: String, context: String? = nil) -> JSONValue {
        var blocks = context.map { [JSONValue.object(["type": .string("text"), "text": .string($0)])] } ?? []
        blocks += images.map(\.block)
        if !text.isEmpty || images.isEmpty {
            blocks.append(.object(["type": .string("text"), "text": .string(text)]))
        }
        return .object(["blocks": .array(blocks), "promptId": .string(promptId)])
    }

    func cancel(chatId: String) async throws { try await post(chatId, "cancel", .object([:])) }
    func setMode(chatId: String, modeId: String) async throws { try await post(chatId, "mode", .object(["modeId": .string(modeId)])) }
    func setModel(chatId: String, modelId: String) async throws { try await post(chatId, "model", .object(["modelId": .string(modelId)])) }

    func setConfigOption(chatId: String, configId: String, value: String) async throws {
        try await post(chatId, "config", .object(["configId": .string(configId), "value": .string(value)]))
    }

    func respondPermission(chatId: String, requestKey: String, optionId: String?) async throws {
        var body: [String: JSONValue] = ["requestKey": .string(requestKey)]
        // optionId 缺省 = 取消（同桌面 respond_acp_permission 的 null）。
        body["optionId"] = optionId.map(JSONValue.string) ?? .null
        try await post(chatId, "permission", .object(body))
    }

    func respondElicitation(chatId: String, requestKey: String, response: JSONValue) async throws {
        try await post(chatId, "elicitation", .object(["requestKey": .string(requestKey), "response": response]))
    }

    func stop(chatId: String) async throws {
        let _: JSONValue = try await send("DELETE", chatPath(chatId), body: nil)
    }

    func handoff(sourceChatId: String, targetEngineId: String, items: [JSONValue], dryRun: Bool) async throws -> ChatHandoffResult {
        let body = ChatHandoff.requestBody(sourceChatId: sourceChatId, targetEngineId: targetEngineId, items: items,
                                           dryRun: dryRun)
        // 换引擎要等电脑端拉起新引擎（首启可能经 npx 下载），超时放宽到与新建对话同级。
        return try await send("POST", "/api/acp/handoff", body: body, timeout: dryRun ? nil : 240,
                              mapError: ChatHandoff.error(status:body:))
    }

    func openStream(chatId: String, afterSeq: Int) async -> AsyncStream<AcpFrame> {
        AcpSocket(request: socketRequest(chatId: chatId, afterSeq: afterSeq)).open()
    }

    // MARK: - Plumbing

    private func chatPath(_ chatId: String) -> String {
        "/api/acp/chats/\(chatId.addingPercentEncoding(withAllowedCharacters: .urlPathAllowed) ?? chatId)"
    }

    func socketRequest(chatId: String, afterSeq: Int) -> URLRequest {
        api.webSocketRequest(path: "/ws/acp/\(chatId)",
                             query: [URLQueryItem(name: "afterSeq", value: String(afterSeq))])
    }

    private func post(_ chatId: String, _ action: String, _ body: JSONValue) async throws {
        let _: JSONValue = try await send("POST", "\(chatPath(chatId))/\(action)", body: body)
    }

    private func get<T: Decodable>(_ path: String) async throws -> T {
        try await send("GET", path, body: nil)
    }

    private func send<T: Decodable>(_ method: String, _ path: String, body: JSONValue?, timeout: TimeInterval? = nil,
                                    mapError: (Int, Data) -> AcpError = AcpError.from(status:body:)) async throws -> T {
        // chatPath 已做百分号编码；用字符串拼接避免 appending(path:) 二次编码。
        guard let url = URL(string: api.baseURL.absoluteString + path) else { throw AcpError.other("地址无效") }
        var request = URLRequest(url: url)
        request.httpMethod = method
        if let timeout { request.timeoutInterval = timeout }
        api.authorize(&request)
        if let body {
            request.setValue("application/json", forHTTPHeaderField: "Content-Type")
            request.httpBody = try Self.encode(body)
        }
        let (data, response): (Data, URLResponse)
        do {
            (data, response) = try await session.data(for: request)
        } catch {
            throw APIError.network(error.localizedDescription)
        }
        let status = (response as? HTTPURLResponse)?.statusCode ?? 0
        switch status {
        case 200..<300: break
        case 401: throw api.unauthorizedError()
        default: throw mapError(status, data)
        }
        do {
            return try JSONDecoder().decode(T.self, from: data.isEmpty ? Data("null".utf8) : data)
        } catch {
            throw APIError.decoding(String(describing: error))
        }
    }
}
