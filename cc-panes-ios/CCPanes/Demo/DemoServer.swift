import Foundation

/// 演示电脑的「服务端」：按 cc-panes-web 的 REST 契约用 `DemoCatalog` 应答。纯同步、进程内，不联网。
/// 可变状态只有手机在演示里新建 / 关闭的会话和定时任务；附件上传只回一个假路径（数据随即丢弃）。
final class DemoServer: @unchecked Sendable {
    static let shared = DemoServer()

    struct Response: Equatable {
        var status: Int
        var body: Data

        static func json(_ object: Any, status: Int = 200) -> Response {
            let data = (try? JSONSerialization.data(withJSONObject: object, options: [.fragmentsAllowed])) ?? Data("null".utf8)
            return Response(status: status, body: data)
        }

        static func notFound(_ message: String = "演示模式下不可用") -> Response {
            .json(["message": message, "code": "DEMO_UNSUPPORTED"], status: 404)
        }
    }

    private struct Created {
        var id: String
        var tool: String
        var projectPath: String
        var workspaceName: String?
        var createdAt: Date
    }

    private let lock = NSLock()
    private var created: [Created] = []
    private var killed = Set<String>()
    private var counter = 0
    private var switched: [String: String] = [:]
    /// 演示里切换过的配置：会话 id → 配置 id。
    private var profiles: [String: String] = [:]
    private var schedules = DemoSchedules()
    private let terminals: DemoTerminalStore

    init(terminals: DemoTerminalStore = .shared) {
        self.terminals = terminals
    }

    func reset() {
        lock.lock()
        created.removeAll()
        killed.removeAll()
        profiles.removeAll()
        switched.removeAll()
        counter = 0
        schedules = DemoSchedules()
        lock.unlock()
    }

    /// 演示里新建的会话用的 CLI（终端录屏按它选）。
    func createdTool(_ sessionId: String) -> String? {
        lock.lock()
        defer { lock.unlock() }
        return created.first { $0.id == sessionId }?.tool
    }

    // MARK: - 路由

    func handle(method: String, path rawPath: String, query: [String: String] = [:], body: Data? = nil,
                now: Date = .now) -> Response {
        let path = rawPath.hasSuffix("/") && rawPath.count > 1 ? String(rawPath.dropLast()) : rawPath
        let parts = path.split(separator: "/").map(String.init)
        guard parts.first == "api" else { return .notFound() }
        let json = body.flatMap { try? JSONSerialization.jsonObject(with: $0) as? [String: Any] } ?? [:]

        let segments = Array(parts.dropFirst())
        if let fixed = route(method + " " + segments.joined(separator: "/"), query: query, json: json, now: now) {
            return fixed
        }
        if segments.first == "tab-schedules" {
            lock.lock()
            defer { lock.unlock() }
            let made = created.map(\.id)
            return schedules.handle(method: method, parts: Array(segments.dropFirst()), query: query, body: body, now: now) { id in
                DemoCatalog.session(id)?.tabId ?? (made.contains(id) ? "t-" + id : nil)
            }
        }
        // 带 id 的路径
        switch (method, segments.count, segments.first ?? "") {
        case ("GET", 2, "layout-snapshot"):
            return .json(DemoCatalog.layoutSnapshot(now: now))
        case ("DELETE", 2, "sessions"):
            lock.lock()
            killed.insert(segments[1])
            schedules.sessionClosed(segments[1], now: now)
            lock.unlock()
            return .json([String: Any]())
        case ("GET", 2, "session-cost"):
            return .json(["rateLimits": DemoCatalog.quota(segments[1], now: now).map { $0 as Any } ?? NSNull()])
        case ("POST", 3, "sessions") where segments[2] == "switch-profile":
            return switchProfile(segments[1], to: json["launchProfileId"] as? String)
        case ("GET", 3, "sessions"):
            let id = segments[1]
            guard isKnown(id) else { return .notFound("会话不存在") }
            switch segments[2] {
            case "recovery-snapshot":
                return recovery(id, query: query)
            case "output":
                let lines = DemoRecording.plainLines(terminals.snapshot(id).text)
                    .filter { !$0.trimmingCharacters(in: .whitespaces).isEmpty }
                let count = max(1, Int(query["lines"] ?? "") ?? 2)
                return .json(["lines": Array(lines.suffix(count))])
            default:
                return .notFound()
            }
        default:
            return .notFound()
        }
    }

    /// 固定路径（`方法 路径`，不含 `/api/` 前缀）。
    private func route(_ key: String, query: [String: String], json: [String: Any], now: Date) -> Response? {
        switch key {
        case "GET health":
            return .json(["ok": true])
        case "GET auth/status":
            return .json(["authRequired": false, "authenticated": true, "readOnly": false])
        case "GET device/info":
            return .json(["hostname": DemoMode.computerName, "os": "macos", "arch": "aarch64", "appVersion": "demo",
                          "defaultCwd": DemoCatalog.root, "instanceId": "demo-instance"])
        case "GET workspaces":
            return .json(DemoCatalog.workspaces())
        case "GET sessions":
            return .json(sessions(now: now))
        case "POST sessions":
            return create(json, now: now)
        case "GET sessions/live-by-resume":
            return .json(["sessionId": liveSession(resume: query["resumeId"]).map { $0 as Any } ?? NSNull()])
        case "GET session-index":
            return .json(DemoCatalog.sessionIndex(now: now).map(Self.encode))
        case "GET launch-profiles":
            return .json([["id": "p-default", "name": "Claude 默认", "targetTools": ["claude"], "isDefault": true],
                          ["id": "p-work", "name": "Claude · 工作账号", "targetTools": ["claude"], "isDefault": false],
                          ["id": "p-codex", "name": "Codex 默认", "targetTools": ["codex"], "isDefault": true]])
        case "GET launch-history":
            return .json(launchHistory(now: now))
        case "POST launch-history":
            return .json([String: Any]())
        case "GET launch-history/by-pty":
            let record = launchHistory(now: now).first { $0["ptySessionId"] as? String == query["ptySessionId"] }
            return .json(record.map { $0 as Any } ?? NSNull())
        case "POST task-bindings/query":
            return .json(["items": DemoCatalog.taskBindings(now: now)])
        case "POST attachments/image":
            return .json(["path": uploadPath("photo-\(nextNumber()).png")])
        case "POST attachments/file":
            let name = (json["fileName"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? "file-\(nextNumber())"
            return .json(["path": uploadPath(name)])
        case "POST push/register":
            return .json(["registered": true, "apnsConfigured": false])
        case "DELETE push/register":
            return .json(["removed": 0])
        case "GET acp/engines":
            return .json([["id": "claude", "label": "Claude", "available": true],
                          ["id": "codex", "label": "Codex", "available": true]])
        case "GET acp/chats", "GET bots", "GET automations", "GET providers":
            return .json([Any]())
        default:
            return nil
        }
    }

    // MARK: - 会话

    private func isKnown(_ id: String) -> Bool {
        DemoCatalog.session(id) != nil || createdTool(id) != nil
    }

    private func sessions(now: Date) -> [[String: Any]] {
        lock.lock()
        let killed = self.killed
        let created = self.created
        lock.unlock()
        let stamp = { (ago: Double) in Int64(now.addingTimeInterval(-ago).timeIntervalSince1970 * 1000) }
        var list: [[String: Any]] = DemoCatalog.sessions.filter { !killed.contains($0.id) }.map { s in
            var item: [String: Any] = ["sessionId": s.id, "status": s.status,
                                       "lastOutputAt": stamp(Double(s.agoSeconds)), "updatedAt": stamp(Double(s.agoSeconds))]
            if let tool = s.toolName { item["currentToolName"] = tool }
            if let prompt = s.lastPrompt { item["lastPrompt"] = prompt }
            return item
        }
        list += created.filter { !killed.contains($0.id) }.map { c in
            let ago = now.timeIntervalSince(c.createdAt)
            return ["sessionId": c.id, "status": "idle", "lastOutputAt": stamp(ago), "updatedAt": stamp(ago)]
        }
        return list
    }

    /// 真电脑会换一个新会话 id；演示的录屏按 id 取，这里新建一条顶上。
    private func switchProfile(_ id: String, to profile: String?) -> Response {
        guard let profile, let session = DemoCatalog.session(id), let resume = session.resumeId else {
            return .json(["code": "NO_CONVERSATION", "message": "这个会话还没有可续接的对话"], status: 409)
        }
        lock.lock()
        counter += 1
        let next = "d-new-\(counter)"
        created.append(Created(id: next, tool: session.cliTool ?? "none", projectPath: DemoCatalog.path(session.project),
                               workspaceName: session.workspace, createdAt: .now))
        killed.insert(id)
        profiles[next] = profile
        switched[resume] = next
        lock.unlock()
        return .json(["ok": true, "tabId": session.tabId, "resumeId": resume])
    }

    private func liveSession(resume: String?) -> String? {
        guard let resume, !resume.isEmpty else { return nil }
        lock.lock()
        let killed = self.killed
        let next = switched[resume]
        lock.unlock()
        if let next { return next }
        return DemoCatalog.sessions.first { $0.resumeId == resume && !killed.contains($0.id) }?.id
    }

    private func create(_ body: [String: Any], now: Date) -> Response {
        let tool = body["cliTool"] as? String ?? "none"
        if let resume = body["resumeId"] as? String, let live = liveSession(resume: resume) {
            return .json(["sessionId": live, "reusedExisting": true])
        }
        lock.lock()
        counter += 1
        let id = "d-new-\(counter)"
        created.append(Created(id: id, tool: tool, projectPath: body["projectPath"] as? String ?? DemoCatalog.root,
                               workspaceName: body["workspaceName"] as? String, createdAt: now))
        lock.unlock()
        return .json(["sessionId": id, "reusedExisting": false])
    }

    private func launchHistory(now: Date) -> [[String: Any]] {
        lock.lock()
        let created = self.created
        let profiles = self.profiles
        lock.unlock()
        let made: [[String: Any]] = created.reversed().map { c in
            ["launchProfileId": profiles[c.id].map { $0 as Any } ?? NSNull(),
             "id": 100 + (Int(c.id.split(separator: "-").last ?? "") ?? 0), "projectName": pathBasename(c.projectPath),
             "projectPath": c.projectPath, "ptySessionId": c.id, "cliTool": c.tool,
             "workspaceName": c.workspaceName.map { $0 as Any } ?? NSNull(), "launchedAt": DemoCatalog.iso(c.createdAt)]
        }
        return made + DemoCatalog.launchHistory(now: now)
    }

    /// 恢复快照：整段输出作 delta；`sinceSeq` 接得上（同 epoch、不超过末尾）时只回其后的增量。
    private func recovery(_ id: String, query: [String: String]) -> Response {
        let (text, end) = terminals.snapshot(id)
        let geometry: [String: Any] = ["cols": DemoCatalog.geometry.cols, "rows": DemoCatalog.geometry.rows]
        var result: [String: Any] = ["delta": text, "endSeq": end, "deltaGeometry": geometry,
                                     "checkpointEpoch": DemoCatalog.epoch]
        if query["epoch"] == DemoCatalog.epoch, let since = query["sinceSeq"].flatMap(UInt64.init), since <= end {
            let bytes = Array(text.utf8)
            result["delta"] = String(decoding: bytes[Int(since)...], as: UTF8.self)
            result["sinceSeq"] = since
        }
        return .json(result)
    }

    // MARK: - 杂项

    private func nextNumber() -> Int {
        lock.lock()
        defer { lock.unlock() }
        counter += 1
        return counter
    }

    private func uploadPath(_ name: String) -> String {
        "/Users/demo/.cc-panes/uploads/" + name.replacingOccurrences(of: " ", with: "_")
    }

    private static func encode(_ entry: SessionIndexEntry) -> [String: Any] {
        var item: [String: Any] = ["sessionId": entry.sessionId, "cliTool": entry.cliTool, "cwd": entry.cwd,
                                   "projectName": entry.projectName, "firstPrompt": entry.firstPrompt,
                                   "lastSummary": entry.lastSummary, "mtimeMs": entry.mtimeMs]
        if let workspace = entry.workspaceName { item["workspaceName"] = workspace }
        if let title = entry.title { item["title"] = title }
        return item
    }
}

/// 把演示地址的 URLSession 请求交给 `DemoServer`（`DemoMode.configure` 挂到会话配置上）。
final class DemoURLProtocol: URLProtocol {
    override class func canInit(with request: URLRequest) -> Bool { DemoMode.isDemo(request.url) }
    override class func canonicalRequest(for request: URLRequest) -> URLRequest { request }

    override func startLoading() {
        guard let url = request.url else {
            client?.urlProtocol(self, didFailWithError: URLError(.badURL))
            return
        }
        let components = URLComponents(url: url, resolvingAgainstBaseURL: false)
        var query: [String: String] = [:]
        for item in components?.queryItems ?? [] { query[item.name] = item.value ?? "" }
        let response = DemoServer.shared.handle(method: request.httpMethod ?? "GET", path: url.path(),
                                                query: query, body: Self.body(of: request))
        let http = HTTPURLResponse(url: url, statusCode: response.status, httpVersion: "HTTP/1.1",
                                   headerFields: ["Content-Type": "application/json"])!
        client?.urlProtocol(self, didReceive: http, cacheStoragePolicy: .notAllowed)
        client?.urlProtocol(self, didLoad: response.body)
        client?.urlProtocolDidFinishLoading(self)
    }

    override func stopLoading() {}

    /// URLSession 会把 httpBody 转成流交给 URLProtocol。
    private static func body(of request: URLRequest) -> Data? {
        if let body = request.httpBody { return body }
        guard let stream = request.httpBodyStream else { return nil }
        stream.open()
        defer { stream.close() }
        var data = Data()
        var buffer = [UInt8](repeating: 0, count: 16 * 1024)
        while stream.hasBytesAvailable {
            let read = stream.read(&buffer, maxLength: buffer.count)
            guard read > 0 else { break }
            data.append(buffer, count: read)
        }
        return data
    }
}
