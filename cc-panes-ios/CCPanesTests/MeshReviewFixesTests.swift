import XCTest
@testable import CCPanes

/// PR #131 iOS 审阅修复（B1、S1~S8 与 nit）的回归测试。
final class LogRedactionTests: XCTestCase {
    private let secretURL = "ws://192.168.1.2:18080/ws/abc?token=ccp_dev_SECRET"

    func testNSErrorDescribedByDomainAndCodeOnly() {
        let error = NSError(domain: NSURLErrorDomain, code: NSURLErrorNetworkConnectionLost,
                            userInfo: [NSURLErrorFailingURLStringErrorKey: secretURL,
                                       NSLocalizedDescriptionKey: "lost \(secretURL)"])
        let text = LogRedaction.describe(error)
        XCTAssertEqual(text, "NSURLErrorDomain#-1005")
        XCTAssertFalse(text.contains("ccp_dev"))
    }

    func testURLErrorAndAPIErrorRedacted() {
        let urlError = URLError(.timedOut, userInfo: [NSURLErrorFailingURLErrorKey: URL(string: secretURL)!])
        XCTAssertFalse(LogRedaction.describe(urlError).contains("token"))
        XCTAssertEqual(LogRedaction.describe(APIError.network("failed \(secretURL)")), "APIError.network")
        XCTAssertEqual(LogRedaction.describe(APIError.http(502, secretURL)), "APIError.http(502)")
        XCTAssertEqual(LogRedaction.describe(nil), "none")
    }

    /// 守卫：源码里不允许把错误描述 / URL 以 `.public` 打进系统日志。
    func testSourcesDoNotLogErrorsOrURLsPublicly() throws {
        let root = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent()
            .appending(path: "CCPanes")
        guard let files = FileManager.default.enumerator(at: root, includingPropertiesForKeys: nil) else {
            throw XCTSkip("源码目录不可见：\(root.path())")
        }
        let banned = ["describing: error", "localizedDescription", "absoluteString", ".url", "request"]
        var hits: [String] = []
        for case let file as URL in files where file.pathExtension == "swift" {
            let text = try String(contentsOf: file, encoding: .utf8)
            for line in text.split(separator: "\n") where line.contains("privacy: .public") {
                // 只看插值段：`\(…, privacy: .public)`
                for segment in line.components(separatedBy: "\\(").dropFirst() {
                    guard let end = segment.range(of: "privacy: .public") else { continue }
                    let expr = segment[..<end.lowerBound]
                    if banned.contains(where: expr.contains) { hits.append("\(file.lastPathComponent): \(line)") }
                }
            }
        }
        XCTAssertTrue(hits.isEmpty, hits.joined(separator: "\n"))
    }
}

final class WebSocketKeepAliveTests: XCTestCase {
    func testHeartbeatReportsFailureOnFirstFailedPing() async {
        let count = Counter()
        let failed = await WebSocketKeepAlive.run(interval: .milliseconds(5)) {
            count.increment() < 3 // 第 3 次失败
        }
        XCTAssertTrue(failed)
        XCTAssertEqual(count.value, 3)
    }

    func testHeartbeatCancelledIsNotFailure() async {
        let task = Task { await WebSocketKeepAlive.run(interval: .seconds(60)) { true } }
        task.cancel()
        let failed = await task.value
        XCTAssertFalse(failed)
    }

    func testOneShotClaimsOnce() {
        let once = OneShot()
        XCTAssertTrue(once.claim())
        XCTAssertFalse(once.claim())
    }

    func testOpenSignalFiresOnceAndReplaysToLateSubscriber() {
        let signal = SocketOpenSignal()
        let count = Counter()
        signal.onOpen { _ = count.increment() }
        XCTAssertFalse(signal.isOpen)
        signal.fire()
        signal.fire()
        XCTAssertEqual(count.value, 1)
        XCTAssertTrue(signal.isOpen)

        let late = Counter()
        signal.onOpen { _ = late.increment() }
        XCTAssertEqual(late.value, 1, "订阅晚于 didOpen 也要收到")
    }

    func testWebSocketRequestKeepsPrefixAndUsesIdleTimeout() {
        let api = APIClient(baseURL: URL(string: "https://box.tail.ts.net/ccpanes/")!, token: "ccp_dev_x")
        let request = api.webSocketRequest(path: "/ws/s1", query: [URLQueryItem(name: "afterSeq", value: "3")])
        XCTAssertEqual(request.url?.absoluteString, "wss://box.tail.ts.net/ccpanes/ws/s1?afterSeq=3&token=ccp_dev_x")
        XCTAssertEqual(request.timeoutInterval, APIClient.webSocketIdleTimeout)
        XCTAssertGreaterThan(request.timeoutInterval, 25 * 2, "空闲超时必须宽于心跳间隔")

        let plain = APIClient(baseURL: URL(string: "http://192.168.1.2:18080")!)
        XCTAssertEqual(plain.terminalSocketRequest(sessionId: "abc").url?.absoluteString, "ws://192.168.1.2:18080/ws/abc")
    }
}

final class ReconnectBackoffTests: XCTestCase {
    func testExponentialCappedAndResettable() {
        var backoff = ReconnectBackoff()
        XCTAssertEqual((0..<8).map { _ in backoff.next() }, [1, 2, 4, 8, 16, 30, 30, 30])
        XCTAssertEqual(backoff.attempt, 8)
        backoff.reset()
        XCTAssertEqual(backoff.next(), 1)
    }
}

final class LoginErrorTests: XCTestCase {
    func testLogin401MapsToInvalidCredentials() async {
        let api = APIClient(baseURL: URL(string: "http://192.168.1.2:18080")!, protocolClasses: [StatusStubProtocol.self])
        do {
            try await api.login(username: "u", password: "wrong")
            XCTFail("应当抛错")
        } catch {
            XCTAssertEqual(LogRedaction.describe(error), "APIError.invalidCredentials")
            XCTAssertEqual(error.localizedDescription, "用户名或密码错误")
        }
    }

    func testOther401StillMeansSessionExpired() async {
        let api = APIClient(baseURL: URL(string: "http://192.168.1.2:18080")!, protocolClasses: [StatusStubProtocol.self])
        do {
            _ = try await api.sessions()
            XCTFail("应当抛错")
        } catch {
            XCTAssertEqual(LogRedaction.describe(error), "APIError.unauthorized")
        }
    }
}

final class InsecureAddressTests: XCTestCase {
    func testClassification() {
        XCTAssertTrue(AddressBook.isInsecurePublic(URL(string: "http://example.com:18080")!))
        XCTAssertTrue(AddressBook.isInsecurePublic(URL(string: "http://8.8.8.8:18080")!))
        XCTAssertFalse(AddressBook.isInsecurePublic(URL(string: "https://example.com")!))
        XCTAssertFalse(AddressBook.isInsecurePublic(URL(string: "http://192.168.1.2:18080")!))
        XCTAssertFalse(AddressBook.isInsecurePublic(URL(string: "http://box.tail1234.ts.net:18080")!))
        XCTAssertFalse(AddressBook.isInsecurePublic(URL(string: "http://100.101.1.2:18080")!))
        XCTAssertFalse(AddressBook.isInsecurePublic(URL(string: "http://mac.local:18080")!))
    }

    func testPairingRejectsPublicPlaintext() {
        XCTAssertThrowsError(try DevicePairing.pairRequest(baseURL: URL(string: "http://example.com")!,
                                                           code: "123456", deviceName: "x")) {
            XCTAssertEqual($0 as? PairingError, .insecureAddress)
        }
        XCTAssertNoThrow(try DevicePairing.pairRequest(baseURL: URL(string: "https://example.com")!,
                                                       code: "123456", deviceName: "x"))
    }

    func testProviderImportRejectsPublicPlaintext() {
        let target = ProviderImportTarget(id: "c", name: "Mac", baseURL: URL(string: "http://example.com:18080")!,
                                          token: "ccp_dev_x")
        XCTAssertThrowsError(try ProviderExportClient.request(target: target, code: "123456")) {
            XCTAssertEqual($0 as? ProviderImportError, .insecureAddress)
        }
    }
}

@MainActor
final class LinkHealthTests: XCTestCase {
    func testOutcomeClassification() {
        XCTAssertEqual(RefreshOutcome.of(APIError.network("x")), .network)
        XCTAssertEqual(RefreshOutcome.of(URLError(.timedOut)), .network)
        XCTAssertEqual(RefreshOutcome.of(APIError.http(500, "")), .failed)
        XCTAssertEqual(RefreshOutcome.combine([.ok, .failed]), .ok)
        XCTAssertEqual(RefreshOutcome.combine([.ok, .network]), .network)
        XCTAssertEqual(RefreshOutcome.combine([.failed]), .failed)
        XCTAssertEqual(RefreshOutcome.combine([]), .skipped)
    }

    func testRepeatedFailuresDemoteOnlineLink() {
        let link = ComputerLink(id: "a")
        link.setStatusForTesting(.online)
        XCTAssertFalse(link.isDue(at: .now))
        for _ in 1..<ComputerLink.maxRefreshFailures { link.recordRefresh(.failed) }
        XCTAssertEqual(link.status, .online)
        link.recordRefresh(.ok)
        XCTAssertEqual(link.refreshFailures, 0, "成功即清零：必须是连续失败")
        for _ in 0..<ComputerLink.maxRefreshFailures { link.recordRefresh(.failed) }
        XCTAssertEqual(link.status, .offline)
        XCTAssertTrue(link.isDue(at: .now), "降级后立即到期，下一轮重新择优")
    }

    func testOneNetworkErrorKeepsTheLinkOnline() {
        let link = ComputerLink(id: "a")
        link.setStatusForTesting(.online)
        link.recordRefresh(.skipped)
        XCTAssertEqual(link.status, .online)
        link.recordRefresh(.network)
        XCTAssertEqual(link.status, .online, "一次超时不算离线")
        XCTAssertTrue(link.isDue(at: .now), "但下一轮重新择优")
        link.recordRefresh(.ok)
        XCTAssertEqual(link.networkFailures, 0)
        for _ in 0..<ComputerLink.maxNetworkFailures { link.recordRefresh(.network) }
        XCTAssertEqual(link.status, .offline)
        XCTAssertTrue(link.isDue(at: .now))
    }

    func testFailedReprobeKeepsOnlineUntilItRepeats() async {
        let computer = Computer(id: "a", name: "a", addresses: ["http://10.0.0.1:1"])
        let vault = TokenVault(store: MemorySecretStore())
        let link = ComputerLink(id: "a")
        link.setStatusForTesting(.online)
        for attempt in 1...ComputerLink.maxNetworkFailures {
            XCTAssertEqual(link.status, .online, "第 \(attempt) 次之前")
            XCTAssertTrue(attempt == 1 || link.isDue(at: .now), "没探通要接着试")
            await link.connect(computer, vault: vault, probe: { _ in false }, mocks: .init()) { _, _, _ in }
        }
        XCTAssertEqual(link.status, .offline)
        await link.connect(computer, vault: vault, probe: { _ in false }, mocks: .init()) { _, _, _ in }
        XCTAssertFalse(link.isDue(at: .now), "已经离线：照常退避")
    }

    func testRequestReconnectMakesOnlineLinkDue() {
        let link = ComputerLink(id: "a")
        link.setStatusForTesting(.online)
        link.requestReconnect()
        XCTAssertEqual(link.status, .online, "强制重连不清空在线状态（画面保留）")
        XCTAssertTrue(link.isDue(at: .now))
    }

    func testUnauthorizedLinkIgnoresRefreshOutcomes() {
        let link = ComputerLink(id: "a")
        link.setStatusForTesting(.unauthorized)
        link.recordRefresh(.network)
        XCTAssertEqual(link.status, .unauthorized)
    }
}

@MainActor
final class ChatListUnsupportedTests: XCTestCase {
    func testStatus404MarksUnsupportedAndSuccessClearsIt() async {
        let service = StubAcpService()
        let model = ChatListModel(service: service)
        service.chatsError = AcpError.http(status: 404, message: "Not Found") // 带文案也要识别
        await model.reload()
        XCTAssertTrue(model.unsupported)
        XCTAssertEqual(model.lastOutcome, .ok)

        service.chatsError = nil
        await model.reload()
        XCTAssertFalse(model.unsupported, "电脑端升级后恢复")
    }

    func testOtherHttpErrorIsNotUnsupported() async {
        let service = StubAcpService()
        service.chatsError = AcpError.http(status: 500, message: "HTTP 404")
        let model = ChatListModel(service: service)
        await model.reload()
        XCTAssertFalse(model.unsupported, "不再按文案匹配")
        XCTAssertEqual(model.lastOutcome, .failed)
    }
}

@MainActor
final class LocalPersistenceTests: XCTestCase {
    private func tempDir() -> URL {
        let dir = FileManager.default.temporaryDirectory.appending(path: "mesh-\(UUID().uuidString)", directoryHint: .isDirectory)
        try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        return dir
    }

    func testWriterKeepsOrderAndDeleteWins() async throws {
        let writer = LocalChatWriter()
        let url = tempDir().appending(path: "c.json")
        var chat = LocalChat(providerId: "p", modelId: "m")
        for i in 0..<50 {
            chat.title = "v\(i)"
            writer.write(chat, to: url)
        }
        await writer.flush()
        let saved = try LocalStorage.decoder.decode(LocalChat.self, from: Data(contentsOf: url))
        XCTAssertEqual(saved.title, "v49", "后入队的快照不能被先入队的覆盖")

        writer.write(chat, to: url)
        writer.remove(url)
        await writer.flush()
        XCTAssertFalse(FileManager.default.fileExists(atPath: url.path()), "删除排在写入之后，不会被复活")
    }

    func testProviderImportDedupesByComputerId() throws {
        let json = #"""
        {"version":1,"providers":[{"id":"relay","name":"Relay","protocol":"anthropic","baseUrl":"https://r.example.com",
         "models":[],"apiKey":"sk-1"}],"skipped":[]}
        """#
        let payload = try JSONDecoder().decode(ProviderExportPayload.self, from: Data(json.utf8))
        let store = LocalProviderStore(directory: tempDir(), secrets: MemorySecretStore())
        _ = try store.importPayload(payload, computerId: "c1", computerName: "Mac mini")
        let renamed = try store.importPayload(payload, computerId: "c1", computerName: "书房 Mac")
        XCTAssertEqual(renamed.updated, ["Relay"], "电脑改名后仍覆盖同一条")
        let other = try store.importPayload(payload, computerId: "c2", computerName: "书房 Mac")
        XCTAssertEqual(other.added, ["Relay"], "同名的另一台电脑是新来源")
        XCTAssertEqual(store.providers.count, 2)
    }

    func testLegacyProviderWithoutComputerIdMatchedByName() {
        let legacy = LocalProvider(name: "Relay", kind: .anthropic, baseURL: "https://r", sourceComputer: "Mac mini",
                                   originId: "relay")
        XCTAssertTrue(LocalProviderStore.isSameOrigin(legacy, originId: "relay", computerId: "c1", computerName: "Mac mini"))
        XCTAssertFalse(LocalProviderStore.isSameOrigin(legacy, originId: "relay", computerId: "c1", computerName: "别的"))
        var upgraded = legacy
        upgraded.sourceComputerId = "c1"
        XCTAssertFalse(LocalProviderStore.isSameOrigin(upgraded, originId: "relay", computerId: "c2", computerName: "Mac mini"))
    }
}

// MARK: - Test doubles

final class Counter: @unchecked Sendable {
    private let lock = NSLock()
    private var count = 0
    var value: Int { lock.withLock { count } }
    /// 返回自增后的值。
    func increment() -> Int { lock.withLock { count += 1; return count } }
}

/// 所有请求一律回 401。
final class StatusStubProtocol: URLProtocol, @unchecked Sendable {
    override class func canInit(with request: URLRequest) -> Bool { true }
    override class func canonicalRequest(for request: URLRequest) -> URLRequest { request }
    override func startLoading() {
        let response = HTTPURLResponse(url: request.url!, statusCode: 401, httpVersion: "HTTP/1.1", headerFields: nil)!
        client?.urlProtocol(self, didReceive: response, cacheStoragePolicy: .notAllowed)
        client?.urlProtocol(self, didLoad: Data())
        client?.urlProtocolDidFinishLoading(self)
    }
    override func stopLoading() {}
}

final class StubAcpService: AcpService, @unchecked Sendable {
    var chatsError: (any Error)?

    func engines() async throws -> [AcpEngineInfo] { [] }
    func chats() async throws -> [AcpChatSummary] {
        if let chatsError { throw chatsError }
        return []
    }
    func history() async throws -> [AcpHistoryEntry] { [] }
    func create(engineId: String, cwd: String, resumeAcpSessionId: String?) async throws -> AcpChatSnapshot {
        AcpChatSnapshot(.object([:]))
    }
    func detail(chatId: String) async throws -> (AcpChatSnapshot, Int?) { (AcpChatSnapshot(.object([:])), nil) }
    func prompt(chatId: String, text: String, promptId: String) async throws {}
    func cancel(chatId: String) async throws {}
    func setMode(chatId: String, modeId: String) async throws {}
    func setModel(chatId: String, modelId: String) async throws {}
    func setConfigOption(chatId: String, configId: String, value: String) async throws {}
    func respondPermission(chatId: String, requestKey: String, optionId: String?) async throws {}
    func respondElicitation(chatId: String, requestKey: String, response: JSONValue) async throws {}
    func stop(chatId: String) async throws {}
    func openStream(chatId: String, afterSeq: Int) async -> AsyncStream<AcpFrame> { AsyncStream { $0.finish() } }
}
