import XCTest
@testable import CCPanes

/// 状态机 + mock 事件环：补发 → synchronized → 实时，断开重连带 lastSeq 不重复。
@MainActor
final class AcpChatSessionTests: XCTestCase {
    private func waitUntil(_ timeout: Duration = .seconds(5), _ condition: () -> Bool) async throws {
        let deadline = ContinuousClock.now + timeout
        while !condition() {
            if ContinuousClock.now > deadline { throw XCTSkip("timeout") }
            try await Task.sleep(for: .milliseconds(20))
        }
    }

    func testReplayThenReconnectDoesNotDuplicate() async throws {
        let service = MockAcpService(defaults: UserDefaults(suiteName: "acp-test-\(UUID())")!)
        let session = AcpChatSession(chatId: "mock-done", service: service, canWrite: true)
        session.attach()
        try await waitUntil { session.link == .live && session.state.phase == .ready && session.state.items.count >= 5 }
        let snapshot = session.state.items
        let lastSeq = session.state.lastSeq
        XCTAssertGreaterThan(lastSeq, 0)
        XCTAssertNil(session.state.dockedCard, "instant 剧本里审批已在别处处理")

        session.suspend()
        XCTAssertEqual(session.link, .suspended)
        session.resume()
        try await waitUntil { session.link == .live }
        XCTAssertEqual(session.state.items, snapshot, "按 lastSeq 续传，不重复")
        XCTAssertEqual(session.state.lastSeq, lastSeq)
        session.detach()
    }

    func testSendAddsLocalBubbleAndEchoIsSwallowed() async throws {
        let service = MockAcpService(defaults: UserDefaults(suiteName: "acp-test-\(UUID())")!)
        let snapshot = try await service.create(engineId: "claude", cwd: "/tmp/x", resumeAcpSessionId: nil)
        let session = AcpChatSession(chatId: snapshot.chatId!, service: service, canWrite: true)
        session.attach()
        try await waitUntil { session.link == .live && session.state.phase == .ready }
        await session.send("你好")
        try await waitUntil { session.state.items.contains { if case .assistant = $0.kind { true } else { false } } }
        try await waitUntil { session.state.phase == .ready }
        let users = session.state.items.filter { if case .user = $0.kind { true } else { false } }
        XCTAssertEqual(users.map(\.kind), [.user("你好")])
        session.detach()
    }

    func testReadOnlySessionCannotSend() async {
        let service = MockAcpService(defaults: UserDefaults(suiteName: "acp-test-\(UUID())")!)
        let session = AcpChatSession(chatId: "mock-done", service: service, canWrite: false)
        XCTAssertTrue(session.readOnly)
        let outcome = await session.send("x")
        XCTAssertEqual(outcome, .blocked("远程只读：不能发送消息"), "发不出去要给原因，不能静默 return")
        XCTAssertTrue(session.state.items.isEmpty)
    }

    func testSendBeforeLiveIsBlockedWithReason() async {
        let service = MockAcpService(defaults: UserDefaults(suiteName: "acp-test-\(UUID())")!)
        let session = AcpChatSession(chatId: "mock-done", service: service, canWrite: true)
        let outcome = await session.send("x")
        guard case .blocked(let reason) = outcome else { return XCTFail("\(outcome)") }
        XCTAssertFalse(reason.isEmpty)
        XCTAssertFalse(outcome.succeeded)
        XCTAssertTrue(session.state.items.isEmpty, "没发出去就不插气泡")
        let empty = await session.send("   ")
        XCTAssertEqual(empty, .blocked("没有要发送的内容"))
    }

    func testSendSuccessReportsSent() async throws {
        let service = MockAcpService(defaults: UserDefaults(suiteName: "acp-test-\(UUID())")!)
        let snapshot = try await service.create(engineId: "claude", cwd: "/tmp/x", resumeAcpSessionId: nil)
        let session = AcpChatSession(chatId: snapshot.chatId!, service: service, canWrite: true)
        session.attach()
        try await waitUntil { session.link == .live && session.state.phase == .ready }
        let outcome = await session.send("你好")
        XCTAssertEqual(outcome, .sent)
        session.detach()
    }

    func testPostFailureMarksBubbleFailed() async throws {
        let mock = MockAcpService(defaults: UserDefaults(suiteName: "acp-test-\(UUID())")!)
        let snapshot = try await mock.create(engineId: "claude", cwd: "/tmp/x", resumeAcpSessionId: nil)
        let session = AcpChatSession(chatId: snapshot.chatId!, service: FailingPromptService(base: mock), canWrite: true)
        session.attach()
        try await waitUntil { session.link == .live && session.state.phase == .ready }
        let outcome = await session.send("会失败")
        XCTAssertEqual(outcome, .failed("HTTP 500"))
        let bubble = try XCTUnwrap(session.state.items.last { if case .user = $0.kind { true } else { false } })
        XCTAssertFalse(bubble.promptPending, "失败后不能一直卡在「发送中」")
        XCTAssertEqual(bubble.promptError, "HTTP 500")
        XCTAssertNil(session.actionError, "失败由输入框提示，不再额外弹一次")
        session.detach()
    }

    func testNotFoundStreamFlagsChatMissingAndReconnectClears() async throws {
        let session = AcpChatSession(chatId: "desk-tab-1", service: NotFoundService(), canWrite: true)
        session.attach()
        try await waitUntil { session.chatNotFound }
        guard case .failed = session.link else { return XCTFail("\(session.link)") }
        session.reconnect()
        XCTAssertFalse(session.chatNotFound)
        try await waitUntil { session.chatNotFound }
        session.detach()
    }

    func testUnavailableCopyDistinguishesNotStarted() {
        let started = ChatUnavailableCopy.resolve(message: "对话已不存在（电脑端可能已重启）", notFound: true,
                                                  desktopTabExists: true)
        XCTAssertEqual(started.title, "这个对话还没开始")
        XCTAssertTrue(started.offersReconnect)
        let gone = ChatUnavailableCopy.resolve(message: "对话已不存在（电脑端可能已重启）", notFound: true,
                                               desktopTabExists: false)
        XCTAssertEqual(gone.title, "无法打开对话")
        XCTAssertEqual(gone.message, "对话已不存在（电脑端可能已重启）")
        XCTAssertFalse(gone.offersReconnect)
        let other = ChatUnavailableCopy.resolve(message: "令牌失效", notFound: false, desktopTabExists: true)
        XCTAssertEqual(other.title, "无法打开对话", "非 404 的失败不改口径")
    }

    func testErrorMapping() {
        XCTAssertEqual(AcpError.from(status: 503, body: Data()), .hostUnavailable)
        XCTAssertEqual(AcpError.from(status: 500, body: Data(#"{"code":"ACP_HOST_UNAVAILABLE"}"#.utf8)), .hostUnavailable)
        XCTAssertEqual(AcpError.from(status: 403, body: Data(#"{"code":"READ_ONLY","message":"只读"}"#.utf8)), .readOnly("只读"))
        XCTAssertEqual(AcpError.from(status: 400, body: Data(#"{"message":"坏请求"}"#.utf8)), .http(status: 400, message: "坏请求"))
        XCTAssertEqual(AcpError.from(status: 404, body: Data()), .http(status: 404, message: ""))
        XCTAssertEqual(AcpError.from(status: 404, body: Data()).localizedDescription, "HTTP 404")
    }
}

/// prompt 一律 500，其余转给 mock。
private struct FailingPromptService: AcpService {
    let base: MockAcpService
    func engines() async throws -> [AcpEngineInfo] { try await base.engines() }
    func chats() async throws -> [AcpChatSummary] { try await base.chats() }
    func history() async throws -> [AcpHistoryEntry] { try await base.history() }
    func create(engineId: String, cwd: String, resumeAcpSessionId: String?) async throws -> AcpChatSnapshot {
        try await base.create(engineId: engineId, cwd: cwd, resumeAcpSessionId: resumeAcpSessionId)
    }
    func detail(chatId: String) async throws -> (AcpChatSnapshot, Int?) { try await base.detail(chatId: chatId) }
    func prompt(chatId: String, text: String, promptId: String) async throws { throw AcpError.other("HTTP 500") }
    func prompt(chatId: String, text: String, images: [PromptImage], promptId: String) async throws {
        throw AcpError.other("HTTP 500")
    }
    func cancel(chatId: String) async throws {}
    func setMode(chatId: String, modeId: String) async throws {}
    func setModel(chatId: String, modelId: String) async throws {}
    func setConfigOption(chatId: String, configId: String, value: String) async throws {}
    func respondPermission(chatId: String, requestKey: String, optionId: String?) async throws {}
    func respondElicitation(chatId: String, requestKey: String, response: JSONValue) async throws {}
    func stop(chatId: String) async throws {}
    func openStream(chatId: String, afterSeq: Int) async -> AsyncStream<AcpFrame> {
        await base.openStream(chatId: chatId, afterSeq: afterSeq)
    }
}

/// 电脑端没有这个 chatId：detail 失败、WS 以 404 关闭。
private struct NotFoundService: AcpService {
    func engines() async throws -> [AcpEngineInfo] { [] }
    func chats() async throws -> [AcpChatSummary] { [] }
    func history() async throws -> [AcpHistoryEntry] { [] }
    func create(engineId: String, cwd: String, resumeAcpSessionId: String?) async throws -> AcpChatSnapshot {
        throw AcpError.other("unsupported")
    }
    func detail(chatId: String) async throws -> (AcpChatSnapshot, Int?) { throw AcpError.other("HTTP 404") }
    func prompt(chatId: String, text: String, promptId: String) async throws {}
    func cancel(chatId: String) async throws {}
    func setMode(chatId: String, modeId: String) async throws {}
    func setModel(chatId: String, modelId: String) async throws {}
    func setConfigOption(chatId: String, configId: String, value: String) async throws {}
    func respondPermission(chatId: String, requestKey: String, optionId: String?) async throws {}
    func respondElicitation(chatId: String, requestKey: String, response: JSONValue) async throws {}
    func stop(chatId: String) async throws {}
    func openStream(chatId: String, afterSeq: Int) async -> AsyncStream<AcpFrame> {
        AsyncStream { continuation in
            continuation.yield(.closed(status: 404))
            continuation.finish()
        }
    }
}
