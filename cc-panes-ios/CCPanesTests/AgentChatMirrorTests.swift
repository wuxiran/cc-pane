import XCTest
@testable import CCPanes

/// 桌面布局里的 agent-chat 标签进镜像：chatId = 标签 id，join `/api/acp/chats`，不与对话列表重复。
final class AgentChatMirrorTests: XCTestCase {
    private func decode(_ json: String) throws -> LayoutSnapshot {
        try JSONDecoder().decode(LayoutSnapshot.self, from: Data(json.utf8))
    }

    /// 真实形态：桌面 Tab 全字段落进快照（`exportLayoutSnapshotPayload` 不裁字段）。
    private let snapshotJSON = """
    {"savedAt":"2026-11-28T06:00:00Z","payload":{"currentLayoutId":"L1","layouts":[
      {"id":"L1","name":"main","rootPane":{"type":"split","direction":"horizontal","children":[
        {"type":"panel","id":"p1","activeTabId":"chat-a","tabs":[
          {"id":"term-1","contentType":"terminal","title":"cc-pane (Claude)","projectPath":"/w/cc-pane","sessionId":"S1"},
          {"id":"chat-a","contentType":"agent-chat","title":"Agent Chat","projectPath":"/w/cc-pane","sessionId":null,
           "agentEngineId":"claude"}
        ]},
        {"type":"panel","id":"p2","tabs":[
          {"id":"chat-b","contentType":"agent-chat","title":"修登录","projectPath":"/w/web","sessionId":null},
          {"id":"bot-reviewer","contentType":"agent-chat","title":"评审 Bot","projectPath":"","sessionId":null}
        ]}
      ]}},
      {"id":"S-star","name":"★","kind":"starred","rootPane":{"id":"p9","tabs":[
        {"id":"chat-a","contentType":"agent-chat","title":"Agent Chat","projectPath":"/w/cc-pane","sessionId":null}
      ]}}
    ]}}
    """

    private func summary(_ id: String, engine: String, status: String, pending: Int = 0,
                         title: String? = nil) -> AcpChatSummary {
        AcpChatSummary(chatId: id, engineId: engine, cwd: "/w/cc-pane", title: title, acpSessionId: "acp-" + id,
                       status: status, lastSeq: 3, origin: "desktop", updatedAt: 1_700_000_000_000,
                       pendingPermissions: pending)
    }

    func testCollectsAgentChatTabsWithTabIdAsChatId() throws {
        let cards = collectSessionCards(try decode(snapshotJSON))
        XCTAssertEqual(cards.map(\.sessionId), ["S1", "chat-a", "chat-b", "bot-reviewer"], "星标镜像去重")
        let chat = try XCTUnwrap(cards.first { $0.sessionId == "chat-a" })
        XCTAssertEqual(chat.kind, .agentChat)
        XCTAssertEqual(chat.cliTool, "claude", "标签上的引擎预选")
        XCTAssertEqual(chat.paneOrdinal, 1)
        XCTAssertTrue(chat.isActiveLeaf, "pane 当前标签")
        XCTAssertEqual(cards.first { $0.sessionId == "S1" }?.kind, .terminal)
        XCTAssertEqual(cards.first { $0.sessionId == "bot-reviewer" }?.title, "评审 Bot")
    }

    func testMissingContentTypeFallsBackSafely() throws {
        let json = """
        {"payload":{"layouts":[{"id":"L","name":"n","rootPane":{"id":"p","tabs":[
          {"id":"legacy","title":"old","projectPath":"/a","sessionId":"S-legacy"},
          {"id":"blank","title":"Agent Chat","projectPath":"/a"}
        ]}}]}}
        """
        let snapshot = try decode(json)
        let tabs = collectPanels(snapshot.layouts[0].rootPane)[0].tabs
        XCTAssertEqual(tabs.map(\.contentType), ["", ""], "缺失回落空串")
        XCTAssertTrue(tabs[0].isTerminal, "带会话 id 的按终端兜底")
        XCTAssertFalse(tabs[1].isTerminal)
        XCTAssertFalse(tabs[1].isAgentChat, "contentType 缺失不猜成对话")
        XCTAssertEqual(collectSessionCards(snapshot).map(\.sessionId), ["S-legacy"])
    }

    func testJoinsLiveChatsAndMarksPhase() throws {
        let chats = [summary("chat-a", engine: "codex", status: "generating", pending: 2, title: "补测试"),
                     summary("chat-b", engine: "claude", status: "ready")]
        let state = buildMirrorState(snapshot: try decode(snapshotJSON),
                                     running: [SessionInfo(sessionId: "S1", status: "waitingInput")],
                                     localLaunches: [:], chats: chats, now: .now)
        let cards = try XCTUnwrap(state.groups.first).cards
        XCTAssertEqual(cards.map(\.sessionId), ["S1", "chat-a", "chat-b", "bot-reviewer"])

        let a = cards[1]
        XCTAssertEqual(a.chat?.liveness, .live)
        XCTAssertEqual(a.cliTool, "codex", "活对话的引擎以服务端为准")
        XCTAssertEqual(a.displayTitle, "补测试", "默认标题换成会话标题")
        XCTAssertEqual(a.phase, .waiting, "待审批 = 等待处理")
        XCTAssertEqual(a.chat?.capsuleText, "2 待审批")
        XCTAssertEqual(a.projectName, "cc-pane")

        let b = cards[2]
        XCTAssertEqual(b.displayTitle, "修登录", "用户起的标签名保留")
        XCTAssertEqual(b.phase, .idle)
        XCTAssertEqual(b.chat?.capsuleText, "就绪")

        let bot = cards[3]
        XCTAssertEqual(bot.chat?.liveness, .notRunning, "活列表里没有 = 未运行")
        XCTAssertEqual(bot.phase, .exited)
        XCTAssertEqual(bot.chat?.capsuleText, "未运行")

        XCTAssertEqual(state.waitingCount, 1, "对话的待审批算在「对话」tab，终端角标只数终端")
        XCTAssertEqual(state.desktopProjectCounts[normalizeProjectPath("/w/cc-pane")], 1, "电脑在跑 N 只数终端")
    }

    func testUnknownLivenessWhenChatListUnavailable() throws {
        let state = buildMirrorState(snapshot: try decode(snapshotJSON), running: [], localLaunches: [:],
                                     chats: nil, now: .now)
        let cards = state.groups.flatMap(\.cards)
        XCTAssertEqual(cards.map(\.sessionId), ["chat-a", "chat-b", "bot-reviewer"], "终端不在活会话被跳过，对话卡照出")
        XCTAssertTrue(cards.allSatisfy { $0.chat?.liveness == .unknown && $0.phase == .idle })
    }

    func testChatCardRoutesToChatScreen() throws {
        let state = buildMirrorState(snapshot: try decode(snapshotJSON),
                                     running: [SessionInfo(sessionId: "S1", status: "idle")], localLaunches: [:],
                                     chats: [summary("chat-a", engine: "claude", status: "ready")], now: .now)
        let cards = try XCTUnwrap(state.groups.first).cards
        let chat = cards[1], term = cards[0]
        XCTAssertEqual(chat.deckItem(computerId: "mac"),
                       DeckItem(kind: .chat, targetId: "chat-a", title: chat.displayTitle, computerId: "mac",
                                engineId: "claude"))
        XCTAssertEqual(term.deckItem(computerId: "mac").kind, .terminal)
        guard case .chat(let route) = chat.destination(computerId: "mac") else { return XCTFail() }
        XCTAssertEqual(route.chatId, "chat-a")
        XCTAssertEqual(MirrorRoute(chat, computerId: "mac"), .chat(route))
        XCTAssertEqual(DeckItem(chat: route).sameTarget(as: DeckItem(chat: ChatRoute(chatId: "chat-a", title: "x",
                                                                                      engineId: "claude",
                                                                                      computerId: "mac"))),
                       true, "与「对话」tab 打开的同一对话是同一窗格")
    }

    func testDeckMirrorOpensChatPanes() throws {
        var group = try XCTUnwrap(buildMirrorState(snapshot: MirrorFixture.snapshot(), running: MirrorFixture.sessions(),
                                                   localLaunches: [:], chats: MirrorFixture.chats(), now: .now)
            .groups.first { $0.layoutId == "L-agent" })
        group.computerId = "mac"
        var bench = WorkbenchState()
        bench.mirror(PaletteRow.mirrorItems(group, computerId: group.computerId))
        XCTAssertEqual(bench.split, .four, "三个 pane → 四分屏（留一格空）")
        XCTAssertEqual((0..<3).map { bench.tab(inCell: $0)?.item.kind }, [.chat, .chat, .chat])
        XCTAssertEqual((0..<3).map { bench.tab(inCell: $0)?.item.targetId }, ["mock-live", "mock-done", "ac-new"])
        XCTAssertNil(bench.tab(inCell: 3))
    }

    func testSearchDoesNotDuplicateLiveChat() throws {
        let chats = [summary("chat-a", engine: "claude", status: "ready", pending: 1, title: "补测试")]
        let state = buildMirrorState(snapshot: try decode(snapshotJSON), running: [], localLaunches: [:],
                                     chats: chats, now: .now)
        let corpus = UnifiedSearch.Corpus(computers: [
            UnifiedSearch.Computer(tag: .init(id: "mac", name: "Mac"), chats: chats, mirror: state.groups),
        ])
        let sections = UnifiedSearch.results("补测试", in: corpus)
        let ids = sections.flatMap(\.hits).map(\.id)
        XCTAssertEqual(ids, ["mac|chat:chat-a"], "活对话只在对话分组出现一次")
        // 未运行的对话标签只在终端分组出现，点按去对话
        let hit = try XCTUnwrap(UnifiedSearch.results("修登录", in: corpus).first?.hits.first)
        guard case .chat(let route) = hit.destination else { return XCTFail("\(hit.destination)") }
        XCTAssertEqual(route.chatId, "chat-b")
        // 空查询的「需要你处理」：待审批只按对话列一次
        XCTAssertEqual(UnifiedSearch.suggestions(corpus).first?.hits.map(\.id), ["mac|chat:chat-a"])
    }
}
