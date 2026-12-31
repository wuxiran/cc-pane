import UIKit
import XCTest
@testable import CCPanes

/// 手机端十个缺陷的回归测试（纯逻辑部分）。
final class ScrollFollowTests: XCTestCase {
    private func geo(_ offset: CGFloat, content: CGFloat = 2000, container: CGFloat = 600) -> ScrollFollow.Geometry {
        ScrollFollow.Geometry(offset: offset, contentHeight: content, containerHeight: container, bottomInset: 0)
    }

    func testStreamingAtBottomKeepsFollowing() {
        var follow = ScrollFollow()
        follow.moved(from: geo(1400), to: geo(1400, content: 2300), cause: .layout)
        XCTAssertTrue(follow.following, "内容变长不是用户在翻")
        XCTAssertTrue(follow.contentArrived())
    }

    func testReadingBackIsNotYankedDown() {
        var follow = ScrollFollow()
        follow.moved(from: geo(1400), to: geo(900), cause: .gesture)
        XCTAssertFalse(follow.contentArrived(), "往上翻着时来新内容不滚动")
        XCTAssertTrue(follow.hasNew)
        follow.moved(from: geo(900), to: geo(1395), cause: .gesture)
        XCTAssertTrue(follow.following, "自己翻回底部就恢复跟随")
        XCTAssertFalse(follow.hasNew)
    }

    func testStatusBarTapStopsFollowingAndKeyboardDoesNot() {
        var follow = ScrollFollow()
        follow.moved(from: geo(1400), to: geo(1400, container: 300), cause: .layout)
        XCTAssertTrue(follow.following, "键盘弹出")
        XCTAssertTrue(follow.needsRealign(from: geo(1400), to: geo(1400, container: 300)), "末尾被挡住要重新滚到底")
        XCTAssertFalse(follow.needsRealign(from: geo(1400), to: geo(1400, content: 2300)))
        follow.moved(from: geo(1400), to: geo(900), cause: .layout)
        XCTAssertTrue(follow.following, "系统排版自己调整位置")
        follow.moved(from: geo(1400), to: geo(1340), cause: .animation)
        XCTAssertTrue(follow.following, "卡片收起带出的小幅动画")
        follow.moved(from: geo(1400), to: geo(0), cause: .animation)
        XCTAssertFalse(follow.following, "点状态栏回顶部")
    }

    func testOwnMessageAndButtonReturnToBottom() {
        var follow = ScrollFollow()
        follow.moved(from: geo(1400), to: geo(200), cause: .gesture)
        XCTAssertTrue(follow.contentArrived(force: true))
        follow.moved(from: geo(1400), to: geo(200), cause: .gesture)
        follow.returnToBottom()
        XCTAssertTrue(follow.following)
    }

    func testSlowDragInsideTheThresholdStopsFollowing() {
        var follow = ScrollFollow()
        follow.moved(from: geo(1400), to: geo(1394), cause: .gesture)
        XCTAssertFalse(follow.contentArrived(), "刚往上拖几 pt 就要让位，否则流式内容一直把人拽回去")
        // 停在 32pt 以内时内容变长不恢复
        follow.moved(from: geo(1394), to: geo(1394, content: 2010), cause: .layout)
        XCTAssertFalse(follow.following)
        follow.moved(from: geo(1394, content: 2010), to: geo(1404, content: 2010), cause: .gesture)
        XCTAssertTrue(follow.following, "自己往回滚就恢复")
    }

    func testBounceAtBottomKeepsFollowing() {
        var follow = ScrollFollow()
        follow.moved(from: geo(1400), to: geo(1430), cause: .gesture)
        follow.moved(from: geo(1430), to: geo(1400), cause: .gesture)
        XCTAssertTrue(follow.following, "到底后的回弹不是在往上翻")
    }
}

final class ComposerDraftRestoreTests: XCTestCase {
    func testRestoringADraftNeverPressesReturn() {
        XCTAssertEqual(ComposerDraft(text: "\n").restorableText, "")
        for text in ["", "\n", "ab\n", "a\nb", "\n\n"] {
            let restored = ComposerDraft(text: text).restorableText
            XCTAssertNil(TerminalPaste.textBeforeReturn(old: "", new: restored), "放回 \(text.debugDescription)")
        }
        XCTAssertEqual(ComposerDraft(text: "ab\n").restorableText, "ab\n", "有字的草稿原样放回")
    }
}

final class TerminalPasteTests: XCTestCase {
    func testSingleLineIsTypedAsIs() {
        XCTAssertEqual(TerminalPaste.payload("/model", bracketed: true), "/model")
    }

    func testMultiLineIsPasted() {
        XCTAssertEqual(TerminalPaste.payload("a\nb\r\nc", bracketed: true), "\u{1b}[200~a\rb\rc\u{1b}[201~")
        XCTAssertEqual(TerminalPaste.payload("a\nb", bracketed: false), "a\rb")
        XCTAssertEqual(TerminalPaste.payload("a\n\u{1b}[201~b", bracketed: true), "\u{1b}[200~a\r[201~b\u{1b}[201~",
                       "内容里的结束标记不能提前收口")
    }

    func testReturnKeyIsRecognized() {
        XCTAssertEqual(TerminalPaste.textBeforeReturn(old: "ab", new: "ab\n"), "ab")
        XCTAssertEqual(TerminalPaste.textBeforeReturn(old: "ab", new: "a\nb"), "ab", "光标在中间")
        XCTAssertEqual(TerminalPaste.textBeforeReturn(old: "", new: "\n"), "", "空着按回车 = 发一个回车")
        XCTAssertEqual(TerminalPaste.textBeforeReturn(old: "a\nb", new: "a\n\nb"), "a\nb")
        XCTAssertNil(TerminalPaste.textBeforeReturn(old: "ab", new: "abc"))
        XCTAssertNil(TerminalPaste.textBeforeReturn(old: "", new: "第一行\n第二行"), "粘贴多行不算按回车")
        XCTAssertNil(TerminalPaste.textBeforeReturn(old: "a\n", new: "a"))
    }

    func testOnlyAlignedLinesWrapByCharacter() {
        XCTAssertFalse(ReflowText.isColumnar("    The connection was refused by the server."))
        XCTAssertFalse(ReflowText.isColumnar("│ Do you want to make this edit to RetryBanner.swift?"), "确认框里的正文")
        XCTAssertTrue(ReflowText.isColumnar("│ name │ status │"))
        XCTAssertTrue(ReflowText.isColumnar("README.md      12 KB"))
    }
}

@MainActor
final class ComposerDraftStoreTests: XCTestCase {
    private var root: URL!

    override func setUp() async throws {
        root = URL.temporaryDirectory.appending(path: "drafts-\(UUID().uuidString)", directoryHint: .isDirectory)
    }

    override func tearDown() async throws { try? FileManager.default.removeItem(at: root) }

    func testDraftSurvivesRestartPerSession() {
        let store = ComposerDraftStore(root: root)
        store.setText("chat|m|a", "写到一半")
        store.setText("chat|m|b", "另一个")
        store.flush()
        let again = ComposerDraftStore(root: root)
        XCTAssertEqual(again.draft("chat|m|a").text, "写到一半")
        XCTAssertEqual(again.draft("chat|m|b").text, "另一个")
        again.setText("chat|m|a", "")
        again.flush()
        XCTAssertTrue(ComposerDraftStore(root: root).draft("chat|m|a").isEmpty, "发出去就清掉")
    }

    func testAttachmentDataIsKeptUntilRemoved() async throws {
        let store = ComposerDraftStore(root: root)
        let id = UUID()
        store.setItems("k", [ComposerDraft.Item(id: id, hasBlob: true)])
        store.saveBlob("k", id: id) { Data([1, 2, 3]) }
        for _ in 0..<100 where store.blob("k", id) == nil { try await Task.sleep(for: .milliseconds(20)) }
        store.flush()
        let again = ComposerDraftStore(root: root)
        XCTAssertEqual(again.draft("k").items.map(\.id), [id])
        XCTAssertEqual(again.blob("k", id), Data([1, 2, 3]))
        again.setItems("k", [])
        XCTAssertNil(again.blob("k", id))
    }

    func testOldDraftsArePruned() {
        let store = ComposerDraftStore(root: root)
        store.setText("k", "旧的")
        store.flush()
        let later = Date().addingTimeInterval(ComposerDraftStore.ttl + 60)
        XCTAssertTrue(ComposerDraftStore(root: root, now: later).draft("k").isEmpty)
    }
}

/// 帧由测试逐个喂的假服务。
private final class ScriptedAcpService: AcpService, @unchecked Sendable {
    struct Unused: Error {}
    private(set) var afterSeqs: [Int] = []
    private var continuation: AsyncStream<AcpFrame>.Continuation?

    func send(_ frames: AcpFrame...) { for frame in frames { continuation?.yield(frame) } }
    func openStream(chatId: String, afterSeq: Int) async -> AsyncStream<AcpFrame> {
        let (stream, continuation) = AsyncStream<AcpFrame>.makeStream()
        await MainActor.run {
            self.continuation = continuation
            afterSeqs.append(afterSeq)
        }
        return stream
    }
    func engines() async throws -> [AcpEngineInfo] { [] }
    func chats() async throws -> [AcpChatSummary] { [] }
    func history() async throws -> [AcpHistoryEntry] { [] }
    func create(engineId: String, cwd: String, resumeAcpSessionId: String?) async throws -> AcpChatSnapshot { throw Unused() }
    func detail(chatId: String) async throws -> (AcpChatSnapshot, Int?) { throw Unused() }
    func prompt(chatId: String, text: String, promptId: String) async throws {}
    func cancel(chatId: String) async throws {}
    func setMode(chatId: String, modeId: String) async throws {}
    func setModel(chatId: String, modelId: String) async throws {}
    func setConfigOption(chatId: String, configId: String, value: String) async throws {}
    func respondPermission(chatId: String, requestKey: String, optionId: String?) async throws {}
    func respondElicitation(chatId: String, requestKey: String, response: JSONValue) async throws {}
    func stop(chatId: String) async throws {}
}

@MainActor
final class ChatStateCacheTests: XCTestCase {
    private func prompt(_ seq: Int, _ text: String) -> AcpFrame {
        .event(AcpEvent(seq: seq, kind: "user_prompt", payload: .from([
            "promptId": "p\(seq)-\(text)", "origin": "desktop", "blocks": [["type": "text", "text": text]],
        ])))
    }

    private func texts(_ session: AcpChatSession) -> [String] {
        session.state.items.compactMap { if case .user(let text) = $0.kind { text } else { nil } }
    }

    private func wait(_ message: String, until done: () -> Bool) async throws {
        for _ in 0..<150 where !done() { try await Task.sleep(for: .milliseconds(20)) }
        XCTAssertTrue(done(), message)
    }

    private func opened(_ cache: ChatStateCache) async throws -> (AcpChatSession, ScriptedAcpService) {
        let count = 1
        let service = ScriptedAcpService()
        let session = AcpChatSession(chatId: "c", service: service, canWrite: true, cache: cache, cacheKey: "m|c")
        session.attach()
        try await wait("应打开事件流") { service.afterSeqs.count == count }
        return (session, service)
    }

    func testReopeningShowsLastContentThenReplacesIt() async throws {
        let cache = ChatStateCache()
        let (first, service) = try await opened(cache)
        XCTAssertTrue(first.state.items.isEmpty)
        service.send(prompt(1, "一"), prompt(2, "二"), .synchronized(lastSeq: 2))
        try await wait("首次同步") { first.link == .live }
        first.detach()

        let (second, next) = try await opened(cache)
        XCTAssertEqual(texts(second), ["一", "二"], "马上有上次的内容")
        XCTAssertEqual(next.afterSeqs, [0], "从头完整重放，不拿旧序号续传")
        XCTAssertFalse(second.canSend, "没连上之前不能发")
        // 电脑重启过：序号从头计、内容不同；同步完之前不动画面，同步完整体换上
        next.send(prompt(1, "新一"))
        try await Task.sleep(for: .milliseconds(80))
        XCTAssertEqual(texts(second), ["一", "二"])
        next.send(prompt(2, "新二"), prompt(3, "新三"), .synchronized(lastSeq: 3))
        try await wait("再次同步") { second.link == .live }
        XCTAssertEqual(texts(second), ["新一", "新二", "新三"])
        next.send(prompt(4, "新四"))
        try await wait("之后照常实时") { self.texts(second).count == 4 }
        second.detach()
    }

    func testMissingChatDropsCachedContent() async throws {
        let cache = ChatStateCache()
        let (first, service) = try await opened(cache)
        service.send(prompt(1, "一"), .synchronized(lastSeq: 1))
        try await wait("首次同步") { first.link == .live }
        first.detach()
        let (second, next) = try await opened(cache)
        next.send(.closed(status: 404))
        try await wait("404") { second.chatNotFound }
        XCTAssertTrue(second.state.items.isEmpty, "显示说明页而不是旧内容")
        XCTAssertNil(cache.state("m|c"))
    }

    func testPendingCardsAreNotRestoredAndCacheIsBounded() {
        let cache = ChatStateCache()
        var state = AcpChatState()
        state.pushNotice("x")
        state.pendingPermissions = [PendingPermission(requestKey: "k", params: .null)]
        cache.store(state, for: "a")
        XCTAssertEqual(cache.state("a")?.pendingPermissions, [])
        for i in 0..<ChatStateCache.capacity { cache.store(state, for: "n\(i)") }
        XCTAssertNil(cache.state("a"), "最久没用的先丢")
    }
}

/// Agent 对话停下来等你时要提醒。
final class ChatAlertTests: XCTestCase {
    private let t0 = Date(timeIntervalSince1970: 1_000_000)

    private func chat(_ status: String, permissions: Int = 0, questions: Int? = nil) -> AcpChatSummary {
        AcpChatSummary(chatId: "c1", engineId: "claude", cwd: "/w/cc-pane", title: "修登录", acpSessionId: "r1",
                       status: status, updatedAt: Int64(t0.timeIntervalSince1970 * 1000), pendingPermissions: permissions,
                       pendingQuestions: questions)
    }

    private func feed(_ tracker: inout SessionAlertTracker, _ s: TimeInterval, _ chat: AcpChatSummary,
                      viewing: Set<String> = []) -> [SessionAlert] {
        let now = t0.addingTimeInterval(s)
        return tracker.observe(computerId: "mac", SessionObservation.from([chat], now: now), now: now, viewing: viewing,
                               prefs: SessionAlertPrefs(enabled: true))
    }

    func testApprovalAndQuestionAlert() {
        var tracker = SessionAlertTracker()
        XCTAssertTrue(feed(&tracker, 0, chat("generating")).isEmpty)
        let alerts = feed(&tracker, 10, chat("generating", permissions: 1))
        XCTAssertEqual(alerts.map(\.body), ["需要你审批"])
        XCTAssertEqual(alerts.first?.displayTitle, "cc-pane")
        XCTAssertEqual(alerts.first?.displayBody, "「修登录」需要你审批")
        XCTAssertTrue(feed(&tracker, 20, chat("generating", permissions: 1)).isEmpty, "同一条不重复")
        XCTAssertEqual(feed(&tracker, 25, chat("generating", permissions: 2)).count, 1, "又来一条要提醒")
        _ = feed(&tracker, 30, chat("generating"))
        XCTAssertEqual(feed(&tracker, 35, chat("generating", permissions: 1)).count, 1, "刚批完又来一个，不受一分钟限制")

        var other = SessionAlertTracker()
        _ = feed(&other, 0, chat("generating"))
        XCTAssertEqual(feed(&other, 10, chat("generating", questions: 1)).map(\.body), ["有问题等你回答"])
    }

    func testViewingChatIsQuiet() {
        var tracker = SessionAlertTracker()
        _ = feed(&tracker, 0, chat("generating"))
        XCTAssertTrue(feed(&tracker, 10, chat("generating", permissions: 1), viewing: ["c1"]).isEmpty)
    }

    func testBlockedChatIgnoresWatchScopeButNotMute() {
        let waiting = SessionAlert(computerId: "mac", sessionId: "c1", title: "t", kind: .waiting,
                                   chat: SessionAlertChat(engineId: "claude"))
        var finished = waiting
        finished.kind = .finished
        func run(_ alert: SessionAlert, _ book: SessionWatchBook) -> Int {
            var policy = LocalAlertPolicy()
            return policy.process([alert], context: [:], book: book, favorites: [], viewing: [], now: t0).count
        }
        var muted = SessionWatchBook()
        muted.setReminder(computerId: "mac", sessionId: "c1", false)
        XCTAssertEqual(run(waiting, SessionWatchBook()), 1, "没在手机上打开过也要提醒")
        XCTAssertEqual(run(finished, SessionWatchBook()), 0, "做完仍按关注范围")
        XCTAssertEqual(run(waiting, muted), 0)
    }

    @MainActor
    func testNotificationOpensChat() throws {
        // 电脑端推送的字段（type / chatId / engineId）
        let target = try XCTUnwrap(SessionAlertTarget(userInfo: [
            "sessionId": "c1", "computerInstanceId": "inst", "kind": "waiting", "type": "chat", "chatId": "c1", "engineId": "codex",
        ], title: "修登录"))
        let hub = ConnectionHub(vault: TokenVault(store: MemorySecretStore()), probe: { _ in false },
                                defaults: UserDefaults(suiteName: "hub-\(UUID().uuidString)")!,
                                contactsService: MockContactsService.shared)
        var mac = Computer(id: "mac", name: "Mac", addresses: ["http://10.0.0.1:1"])
        mac.instanceId = "inst"
        hub.sync([mac])
        guard case .chat(let route) = SessionNotifier.shared.route(for: target, hub: hub) else { return XCTFail("应进对话页") }
        XCTAssertEqual(route, ChatRoute(chatId: "c1", title: "修登录", engineId: "codex", computerId: "mac"))
        // 本地通知走同一套字段
        XCTAssertEqual(SessionAlertTarget(userInfo: target.userInfo)?.chatEngineId, "codex")
        let terminal = SessionAlertTarget(sessionId: "s1", computerId: "mac")
        guard case .terminal = SessionNotifier.shared.route(for: terminal, hub: hub) else { return XCTFail("终端照旧") }
    }
}

@MainActor
final class HubAndCountTests: XCTestCase {
    func testStatusCountMatchesSearchSuggestions() {
        let waiting = MirrorCard(sessionId: "s1", title: "终端",
                                 info: SessionInfo(sessionId: "s1", status: "waitingInput", lastOutputAt: 0, updatedAt: 0,
                                                   pid: nil, exitCode: nil, currentToolName: nil, currentToolSummary: nil,
                                                   runtimeKind: nil))
        let corpus = UnifiedSearch.Corpus(computers: [
            .init(tag: .init(id: "m", name: "Mac"),
                  chats: [AcpChatSummary(chatId: "a", engineId: "claude", pendingPermissions: 1),
                          AcpChatSummary(chatId: "b", engineId: "claude", pendingPermissions: 0, pendingQuestions: 1),
                          AcpChatSummary(chatId: "c", engineId: "claude", pendingPermissions: 0)],
                  mirror: [MirrorGroup(kind: .layout, title: "布局", cards: [waiting])]),
        ])
        let items = HomeStatusModel.pendingItems(corpus)
        XCTAssertEqual(items.count, 3)
        XCTAssertEqual(items.count, UnifiedSearch.suggestions(corpus).first?.total, "底部数字与搜索页一致")
        XCTAssertTrue(items.contains { if case .terminal = $0 { true } else { false } })
    }

    func testSlowComputerDoesNotBlockOthers() async throws {
        let hub = ConnectionHub(vault: TokenVault(store: MemorySecretStore()),
                                probe: { url in
                                    if url.absoluteString.contains("10.0.0.9") { try? await Task.sleep(for: .seconds(3)) }
                                    return false
                                },
                                defaults: UserDefaults(suiteName: "hub-\(UUID().uuidString)")!,
                                contactsService: MockContactsService.shared)
        hub.sync([Computer(id: "slow", name: "慢", addresses: ["http://10.0.0.9:1"]),
                  Computer(id: "fast", name: "快", addresses: ["http://10.0.0.1:1"])])
        hub.beginCycle()
        for _ in 0..<50 where hub.link("fast")?.status != .offline { try await Task.sleep(for: .milliseconds(20)) }
        XCTAssertEqual(hub.link("fast")?.status, .offline, "快的那台先有结果")
        XCTAssertEqual(hub.link("slow")?.status, .connecting)
        // 慢的还没完，快的到点照样能再连一轮
        hub.link("fast")?.markDue()
        hub.beginCycle()
        for _ in 0..<50 where hub.link("fast")?.failures != 2 { try await Task.sleep(for: .milliseconds(20)) }
        XCTAssertEqual(hub.link("fast")?.failures, 2)
        XCTAssertEqual(hub.link("slow")?.failures, 0, "慢的同时只有一轮在跑")
    }

    func testSubagentRecordsAreNotResumable() {
        XCTAssertFalse(SessionIndexEntry(sessionId: "agent-a977bfe92d2a1cd50", cliTool: "claude", cwd: "/p").isResumable)
        XCTAssertTrue(SessionIndexEntry(sessionId: "26a63c09-c1ef-42ae-a8cd-fc35de62366a", cliTool: "claude", cwd: "/p").isResumable)
        XCTAssertTrue(SessionIndexEntry(sessionId: "agent-x", cliTool: "codex", cwd: "/p").isResumable)
    }
}
