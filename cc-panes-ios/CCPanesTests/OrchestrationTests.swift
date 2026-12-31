import XCTest
@testable import CCPanes

final class OrchestrationTests: XCTestCase {
    private let now = parseServerTimestamp("2026-12-01T12:00:00Z")!

    private func card(_ session: String, _ title: String, tab: String? = nil, status: String = "active",
                      activeLeaf: Bool = false) -> MirrorCard {
        MirrorCard(sessionId: session, title: title, info: SessionInfo(sessionId: session, status: status),
                   isActiveLeaf: activeLeaf, tab: tab.map { LayoutTabMeta(tabId: $0) })
    }

    private func worker(_ id: String, session: String?, status: String = "running", updated: String = "2026-12-01T11:00:00Z",
                        parentId: String? = nil, parentTab: String? = nil, parentSession: String? = nil) -> TaskBindingSummary {
        TaskBindingSummary(id: id, title: "worker-\(id)", parentId: parentId, sessionId: session, status: status,
                           updatedAt: updated, parentTabId: parentTab, parentSessionId: parentSession)
    }

    // MARK: - 解码

    func testDecodesEnvelopeParentsAndToleratesOddMetadata() throws {
        let json = """
        {"items":[
          {"id":"a","title":"W1","role":"task","status":"running","progress":0,"projectPath":"/r","cliTool":"claude",
           "sortOrder":0,"createdAt":"2026-11-30T17:42:33.171570+00:00","updatedAt":"2026-11-30T17:42:33.171570+00:00",
           "sessionId":"pty-w1",
           "metadata":{"dispatchEnvelope":{"parentSessionId":"pty-old","parentTabId":"tab-m","mode":"prompt"}}},
          {"id":"b","title":"W2","status":"completed","metadata":"not-an-object"},
          {"id":"c","title":"W3","status":"failed","parentId":"a"}
        ],"total":3,"hasMore":false}
        """
        let page = try JSONDecoder().decode(TaskBindingPage.self, from: Data(json.utf8))
        XCTAssertEqual(page.items.count, 3)
        XCTAssertEqual(page.items[0].parentTabId, "tab-m")
        XCTAssertEqual(page.items[0].parentSessionId, "pty-old")
        XCTAssertNotNil(page.items[0].updatedDate)
        XCTAssertNil(page.items[1].parentTabId)
        XCTAssertFalse(page.items[1].hasParentHint)
        XCTAssertEqual(page.items[2].parentBinding, "a")
    }

    func testParsesMicrosecondTimestamps() {
        let date = parseServerTimestamp("2026-11-30T17:42:33.171570+00:00")
        XCTAssertEqual(date, parseServerTimestamp("2026-11-30T17:42:33Z"))
        XCTAssertNil(parseServerTimestamp("garbage"))
    }

    // MARK: - 解析

    func testParentTabIdFindsRestartedMasterEvenWhenSessionIsStale() {
        // master 恢复过：派发时的 PTY（pty-old）已不在，但 tab 还是同一个
        let master = card("pty-new", "WCS-集成负责人", tab: "tab-m")
        let w1 = card("pty-w1", "P2-框架", tab: "tab-w1")
        let index = OrchestrationResolver.resolve(
            bindings: [worker("1", session: "pty-w1", parentTab: "tab-m", parentSession: "pty-old")],
            cards: [master, w1], now: now)
        XCTAssertEqual(index.groups.count, 1)
        XCTAssertEqual(index.groups[0].master?.sessionId, "pty-new")
        XCTAssertEqual(index.groups[0].workers.first?.state, .running)
        XCTAssertEqual(index.masterOfWorker["pty-w1"]?.sessionId, "pty-new")
    }

    func testTabWithSplitLeavesPrefersRecordedSessionThenActiveLeaf() {
        let shell = card("pty-shell", "shell", tab: "tab-m")
        let agent = card("pty-agent", "master", tab: "tab-m", activeLeaf: true)
        let w = card("pty-w", "w")
        var index = OrchestrationResolver.resolve(
            bindings: [worker("1", session: "pty-w", parentTab: "tab-m", parentSession: "pty-shell")],
            cards: [shell, agent, w], now: now)
        XCTAssertEqual(index.groups.first?.master?.sessionId, "pty-shell")
        index = OrchestrationResolver.resolve(
            bindings: [worker("1", session: "pty-w", parentTab: "tab-m", parentSession: "pty-gone")],
            cards: [shell, agent, w], now: now)
        XCTAssertEqual(index.groups.first?.master?.sessionId, "pty-agent")
    }

    func testParentBindingResolvesThroughItsCurrentSession() {
        let leader = TaskBindingSummary(id: "L", title: "leader", role: "leader", sessionId: "pty-leader", status: "running")
        let index = OrchestrationResolver.resolve(
            bindings: [worker("1", session: "pty-w", parentId: "L"), leader],
            cards: [card("pty-leader", "Leader"), card("pty-w", "w")], now: now)
        XCTAssertEqual(index.groups.count, 1)
        XCTAssertEqual(index.groups[0].master?.displayTitle, "Leader")
    }

    func testParentSessionIdFallbackForOldEnvelopes() {
        let index = OrchestrationResolver.resolve(
            bindings: [worker("1", session: "pty-w", parentSession: "pty-m")],
            cards: [card("pty-m", "master", tab: "tab-m"), card("pty-w", "w", status: "waitingInput")], now: now)
        XCTAssertEqual(index.groups.first?.master?.sessionId, "pty-m")
        XCTAssertEqual(index.groups.first?.workers.first?.state, .waiting)
        XCTAssertEqual(index.groups.first?.counts.summary, "1 个 worker（1 等你）")
    }

    func testEndedMastersAndDirectDispatchesAreShownNotDropped() {
        let index = OrchestrationResolver.resolve(
            bindings: [
                worker("1", session: "pty-w1", parentSession: "pty-dead"),
                TaskBindingSummary(id: "2", title: "worker-2", sessionId: "pty-w2", status: "running",
                                   updatedAt: "2026-12-01T11:00:00Z"), // 派发出来但没有父信息
                worker("3", session: "pty-gone", parentSession: "pty-dead"), // master 不在、自己也不在，但 24h 内有更新
                TaskBindingSummary(id: "4", title: "manual", sessionId: "pty-w4", status: "running",
                                   updatedAt: "2026-12-01T11:00:00Z", isDispatched: false), // 手工建的绑定
            ],
            cards: [card("pty-w1", "w1"), card("pty-w2", "w2"), card("pty-w4", "w4")], now: now)
        XCTAssertEqual(index.groups.map(\.id), ["ended:pty-dead", OrchestrationGroup.directId])
        XCTAssertEqual(index.groups[0].kind, .ended)
        XCTAssertEqual(index.groups[0].title, "master 已结束")
        XCTAssertEqual(Set(index.groups[0].workers.map(\.id)), ["1", "3"])
        XCTAssertEqual(index.groups[1].title, "直接派发")
        XCTAssertEqual(index.groups[1].workers.map(\.id), ["2"])
        XCTAssertNil(index.masterOfWorker["pty-w1"])
    }

    func testEndedMasterUsesTheRecordedTitle() {
        let binding = TaskBindingSummary(id: "1", title: "w", sessionId: "pty-w", status: "running",
                                         updatedAt: "2026-12-01T11:00:00Z", parentSessionId: "pty-dead",
                                         parentTitle: "WCS 主控")
        let index = OrchestrationResolver.resolve(bindings: [binding], cards: [card("pty-w", "w")], now: now)
        XCTAssertEqual(index.groups.first?.title, "WCS 主控")
        XCTAssertEqual(index.groups.first?.statusNote, "master 已结束")
    }

    func testAgentChatMasterGroupsItsWorkers() {
        var chat = card("tab-chat", "主控对话")
        chat.chat = MirrorChat(chatId: "tab-chat", liveness: .live)
        let binding = TaskBindingSummary(id: "1", title: "w", sessionId: "pty-w", status: "running",
                                         updatedAt: "2026-12-01T11:00:00Z", parentTabId: "tab-chat",
                                         parentChatId: "tab-chat", origin: "agentChat")
        let index = OrchestrationResolver.resolve(bindings: [binding], cards: [chat, card("pty-w", "w")], now: now)
        XCTAssertEqual(index.groups.count, 1)
        XCTAssertEqual(index.groups[0].kind, .live)
        XCTAssertEqual(index.groups[0].master?.isAgentChat, true)
        XCTAssertEqual(index.groups[0].title, "主控对话")
        XCTAssertEqual(index.masterOfWorker["pty-w"]?.sessionId, "tab-chat")
        // 只记了 parentTabId（= 对话标签 id）也能对上
        let byTab = TaskBindingSummary(id: "2", title: "w", sessionId: "pty-w", status: "running",
                                       updatedAt: "2026-12-01T11:00:00Z", parentTabId: "tab-chat")
        let index2 = OrchestrationResolver.resolve(bindings: [byTab], cards: [chat, card("pty-w", "w")], now: now)
        XCTAssertEqual(index2.groups.first?.master?.sessionId, "tab-chat")
    }

    func testLiveMasterIsNotRepeatedInsideTheDirectGroup() {
        let index = OrchestrationResolver.resolve(
            bindings: [
                worker("w", session: "pty-w", parentTab: "tab-m"),
                TaskBindingSummary(id: "m", title: "master-binding", sessionId: "pty-m", status: "running",
                                   updatedAt: "2026-12-01T11:00:00Z"),
            ],
            cards: [card("pty-m", "master", tab: "tab-m"), card("pty-w", "w")], now: now)
        XCTAssertEqual(index.groups.map(\.id), ["pty-m"])
    }

    func testDecodesChatParentAndMarksEnvelopeBindingsAsDispatched() throws {
        let json = """
        {"items":[
          {"id":"a","title":"W1","status":"running","sessionId":"pty-w1",
           "metadata":{"dispatchEnvelope":{"parentChatId":"tab-chat","parentTitle":"主控","origin":"agentChat"}}},
          {"id":"b","title":"plain","status":"running","metadata":{"other":1}}
        ]}
        """
        let page = try JSONDecoder().decode(TaskBindingPage.self, from: Data(json.utf8))
        XCTAssertEqual(page.items[0].parentChatId, "tab-chat")
        XCTAssertEqual(page.items[0].parentTitle, "主控")
        XCTAssertEqual(page.items[0].origin, "agentChat")
        XCTAssertTrue(page.items[0].isDispatched)
        XCTAssertTrue(page.items[0].hasParentHint)
        XCTAssertFalse(page.items[1].isDispatched)
    }

    func testGroupsTouchingAPageIncludeMasterOrWorkerCards() {
        let index = OrchestrationResolver.resolve(
            bindings: [worker("1", session: "pty-w", parentTab: "tab-m")],
            cards: [card("pty-m", "master", tab: "tab-m"), card("pty-w", "w")], now: now)
        XCTAssertEqual(index.groups(touching: ["pty-w"]).count, 1)
        XCTAssertEqual(index.groups(touching: ["pty-m"]).count, 1)
        XCTAssertTrue(index.groups(touching: ["pty-other"]).isEmpty)
    }

    func testMasterWithOnlyOldFinishedWorkersIsHidden() {
        let master = card("pty-m", "master", tab: "tab-m")
        let old = "2026-11-28T09:00:00Z"
        let hidden = OrchestrationResolver.resolve(
            bindings: [
                worker("1", session: "pty-a", status: "completed", updated: old, parentTab: "tab-m"),
                worker("2", session: "pty-b", status: "failed", updated: old, parentTab: "tab-m"),
            ],
            cards: [master], now: now)
        XCTAssertTrue(hidden.groups.isEmpty)

        // 同样都结束了，但最近 24h 内有更新 → 仍展示
        let recent = OrchestrationResolver.resolve(
            bindings: [worker("1", session: "pty-a", status: "completed", updated: "2026-12-01T08:00:00Z", parentTab: "tab-m")],
            cards: [master], now: now)
        XCTAssertEqual(recent.groups.count, 1)
        XCTAssertEqual(recent.groups[0].counts.summary, "1 个 worker（1 完成）")
    }

    func testStaleRunningBindingWithoutLiveSessionDoesNotKeepMasterVisible() {
        // 绑定一直停在 running，但会话早没了（3 天前）
        let index = OrchestrationResolver.resolve(
            bindings: [worker("1", session: "pty-dead", status: "running", updated: "2026-11-28T09:00:00Z", parentTab: "tab-m")],
            cards: [card("pty-m", "master", tab: "tab-m")], now: now)
        XCTAssertTrue(index.groups.isEmpty)
    }

    func testDuplicateBindingsForSameSessionKeepNewestAndSelfDispatchIgnored() {
        let master = card("pty-m", "master", tab: "tab-m")
        let index = OrchestrationResolver.resolve(
            bindings: [
                worker("new", session: "pty-w", status: "running", parentTab: "tab-m"),
                worker("old", session: "pty-w", status: "failed", parentTab: "tab-m"),
                worker("self", session: "pty-m", parentTab: "tab-m"),
            ],
            cards: [master, card("pty-w", "w")], now: now)
        XCTAssertEqual(index.groups.count, 1)
        XCTAssertEqual(index.groups[0].workers.map(\.id), ["new"])
    }

    func testCountsAndOrderingPutWaitingMastersFirst() {
        let a = card("pty-a", "A", tab: "tab-a")
        let b = card("pty-b", "B", tab: "tab-b")
        let index = OrchestrationResolver.resolve(
            bindings: [
                worker("1", session: "pty-a1", parentTab: "tab-a"),
                worker("2", session: "pty-a2", parentTab: "tab-a"),
                worker("3", session: "pty-b1", parentTab: "tab-b"),
                worker("4", session: "pty-b2", status: "completed", parentTab: "tab-b"),
            ],
            cards: [a, b, card("pty-a1", "a1"), card("pty-a2", "a2"),
                    card("pty-b1", "b1", status: "waitingInput"), card("pty-b2", "b2", status: "idle")],
            now: now)
        XCTAssertEqual(index.groups.map(\.master?.sessionId), ["pty-b", "pty-a"])
        XCTAssertEqual(index.groups[0].counts.summary, "2 个 worker（1 等你 · 1 完成）")
        XCTAssertEqual(index.groups[1].counts.summary, "2 个 worker（2 在跑）")
        XCTAssertEqual(index.groups[0].workers.map(\.state), [.waiting, .done])
    }

    // MARK: - 缓存

    @MainActor
    func testIndexIsResolvedOnceUntilSomethingChanges() {
        let store = OrchestrationStore()
        let items = [worker("1", session: "w", parentSession: "m")]
        store.store(items, for: "mac")
        let cards = [card("m", "主"), card("w", "活")]
        for _ in 0..<5 { XCTAssertEqual(store.index(for: "mac", cards: cards, now: now).groups.count, 1) }
        XCTAssertEqual(store.resolveCount, 1, "重绘不重算")
        _ = store.index(for: "mac", cards: [card("m", "改名"), card("w", "活")], now: now)
        XCTAssertEqual(store.resolveCount, 2, "卡片变了")
        store.store(items + [worker("2", session: nil, parentSession: "m")], for: "mac")
        _ = store.index(for: "mac", cards: [card("m", "改名"), card("w", "活")], now: now)
        XCTAssertEqual(store.resolveCount, 3, "绑定变了")
        _ = store.index(for: "mac", cards: [card("m", "改名"), card("w", "活")], now: now.addingTimeInterval(61))
        XCTAssertEqual(store.resolveCount, 4, "时间窗按分钟更新")
    }
}
