import XCTest
@testable import CCPanes

/// 「会话」首页：合并去重、分组，以及 leader 不被 worker 挤走。
final class SessionHomeTests: XCTestCase {
    private let now = parseServerTimestamp("2026-12-01T12:00:00Z")!

    private func card(_ id: String, _ title: String? = nil, status: String = "active", at: Int64 = 1_000,
                      project: String? = nil, chat: Bool = false) -> MirrorCard {
        var card = MirrorCard(sessionId: id, title: title ?? id,
                              info: SessionInfo(sessionId: id, status: status, lastOutputAt: at), projectName: project)
        if chat { card.chat = MirrorChat(chatId: id, liveness: .live) }
        return card
    }

    private func binding(_ session: String, parent: String, status: String = "running") -> TaskBindingSummary {
        TaskBindingSummary(id: "b-\(session)", title: session, parentId: nil, sessionId: session, status: status,
                           updatedAt: "2026-12-01T11:00:00Z", parentTabId: nil, parentSessionId: parent)
    }

    private func source(_ cards: [MirrorCard], bindings: [TaskBindingSummary] = []) -> SessionHome.Source {
        SessionHome.Source(computerId: "c", cards: cards,
                           orchestration: OrchestrationResolver.resolve(bindings: bindings, cards: cards, now: now))
    }

    private func build(_ source: SessionHome.Source, book: SessionMarkBook = .init(), only: Set<String>? = nil) -> SessionHome {
        SessionHome.build([source], book: book, only: only, now: now)
    }

    private func ids(_ sessions: [HomeSession]) -> [String] { sessions.map(\.sessionId) }

    func testManyWorkersNeverPushTheLeaderAway() {
        let workers = (0..<40).map { card("w\($0)", at: Int64(10_000 + $0)) }
        let home = build(source(workers + [card("lead", "负责人", at: 1)],
                                bindings: workers.map { binding($0.sessionId, parent: "lead") }))
        XCTAssertEqual(home.teams.count, 1)
        XCTAssertEqual(home.teams.first?.leader?.title, "负责人")
        XCTAssertEqual(home.teams.first?.group.workers.count, 40)
        XCTAssertTrue(home.active.isEmpty, "worker 和 leader 都不再混进普通列表")
    }

    /// 以 API 错误结束的会话（电脑端 `error`）进「需要你」，不算「进行中」。
    func testErroredSessionNeedsYouInsteadOfRunning() {
        let home = build(source([card("run"), card("err", status: "error")]))
        XCTAssertEqual(ids(home.active), ["run"])
        XCTAssertEqual(ids(home.needsYou), ["err"])
        XCTAssertEqual(home.needsYou.first?.state, .failed)
    }

    func testOnlyRunningSessionsCountAsInProgress() {
        let home = build(source([card("run"), card("rest", status: "idle")]))
        XCTAssertEqual(ids(home.active), ["run"])
        XCTAssertEqual(ids(home.idle), ["rest"])
    }

    /// 电脑端重启后会话都换了新 id，早就交过活的 worker 仍归在 leader 下面。
    func testTeamSurvivesDesktopRestart() {
        func open(_ id: String, _ title: String, tab: String, status: String = "idle") -> MirrorCard {
            var card = card(id, title, status: status)
            card.projectPath = "/w/app"
            card.tab = LayoutTabMeta(tabId: tab)
            return card
        }
        func old(_ title: String) -> TaskBindingSummary {
            TaskBindingSummary(id: "b-" + title, title: title, sessionId: "old-" + title, status: "completed",
                               updatedAt: "2026-11-01T00:00:00Z", parentTabId: "tab-lead",
                               parentSessionId: "old-lead", projectPath: "/w/app")
        }
        let home = build(source([open("new-lead", "总控", tab: "tab-lead"), open("new-a", "A 账号", tab: "a"),
                                 open("new-b", "B 产品", tab: "b", status: "active"),
                                 open("x1", "重名", tab: "x1"), open("x2", "重名", tab: "x2")],
                                bindings: [old("A 账号"), old("B 产品"), old("重名"), old("早关掉的")]))
        XCTAssertEqual(home.teams.map(\.title), ["总控"])
        XCTAssertEqual(home.teams.first?.active.compactMap { $0.card?.sessionId }, ["new-b", "new-a"])
        XCTAssertEqual(home.teams.first?.active.map(\.state), [.running, .done])
        XCTAssertEqual(Set(ids(home.idle)), ["x1", "x2"], "对不准是谁的不乱归")
        XCTAssertTrue(home.active.isEmpty)
    }

    func testWaitingWorkerSurfacesWithItsLeaderName() {
        let home = build(source([card("lead", "负责人"), card("w1", status: "waitingInput"), card("w2")],
                                bindings: [binding("w1", parent: "lead"), binding("w2", parent: "lead")]))
        XCTAssertEqual(ids(home.needsYou), ["w1"])
        XCTAssertEqual(home.needsYou.first?.leaderTitle, "负责人")
        XCTAssertEqual(home.teams.count, 1)
    }

    func testTeamOrderIgnoresActivity() {
        func order(_ a: Int64, _ b: Int64) -> [String] {
            build(source([card("l1", "甲", at: a), card("l2", "乙", at: b), card("w1"), card("w2")],
                         bindings: [binding("w1", parent: "l1"), binding("w2", parent: "l2")])).teams.map(\.id)
        }
        XCTAssertEqual(order(1, 9_000), order(9_000, 1))
    }

    func testDesktopChatTabAndChatListShowOnce() {
        var input = source([card("chat-1", "标签", chat: true)])
        input.chats = [AcpChatSummary(chatId: "chat-1", engineId: "claude", acpSessionId: "r1", pendingPermissions: 1),
                       AcpChatSummary(chatId: "chat-2", engineId: "codex", acpSessionId: "r2")]
        input.chatHistory = [AcpHistoryEntry(acpSessionId: "r1", engineId: "claude", cwd: "/w", title: "旧"),
                             AcpHistoryEntry(acpSessionId: "r9", engineId: "claude", cwd: "/w", title: "历史")]
        let home = build(input)
        XCTAssertEqual(ids(home.needsYou), ["chat-1"])
        XCTAssertEqual(home.needsYou.first?.state, .approval)
        XCTAssertEqual(ids(home.idle), ["chat-2"])
        XCTAssertEqual(home.recent.map(\.id), ["c|r9"], "正在跑的对话不再出现在历史里")
    }

    /// 「全部历史」：Agent 对话也列出来，同一个对话不因为也在会话索引里就再列一遍。
    func testHistoryListsAgentChatsOnce() {
        func row(_ id: String, at: Int64, live: MirrorCard? = nil) -> SessionRow {
            SessionRow(computerId: "c", entry: SessionIndexEntry(
                sessionId: id, cliTool: "claude", cwd: "/w/app", workspaceName: nil, firstPrompt: "", title: id,
                lastSummary: "", mtimeMs: at), title: id, live: live)
        }
        let live = card("pty", at: 9)
        var input = source([live])
        input.chats = [AcpChatSummary(chatId: "chat", engineId: "codex", acpSessionId: "r-open", updatedAt: 50)]
        input.chatHistory = [
            AcpHistoryEntry(acpSessionId: "r-chat", engineId: "claude", cwd: "/w/app", title: "修登录", updatedAt: 40),
            AcpHistoryEntry(acpSessionId: "r-live", engineId: "claude", cwd: "/w/app", title: "已转成终端", updatedAt: 5),
        ]
        input.rows = [row("r-open", at: 60), row("r-chat", at: 45), row("r-live", at: 30, live: live), row("r-old", at: 10)]
        let items = SessionHome.history([input], book: .init())
        XCTAssertEqual(items.map(\.id), ["c|chat", "c|r-chat", "c|r-live", "c|r-old"])

        XCTAssertEqual(items.filter { $0.matches(kind: .chat) }.map(\.id), ["c|chat", "c|r-chat"])
        XCTAssertEqual(items.filter { $0.matches(kind: .terminal) }.map(\.id), ["c|r-live", "c|r-old"])
        XCTAssertEqual(items.filter { $0.matches("修登录") }.map(\.id), ["c|r-chat"])
    }

    func testUnreadSnoozedAndLayoutFilter() {
        var book = SessionMarkBook()
        book.setUnread("c|done", true, now: now)
        book.snooze("c|later", until: now.addingTimeInterval(600), now: now)
        let input = source([card("done", status: "idle"), card("later", status: "waitingInput"), card("run")])
        let home = build(input, book: book)
        XCTAssertEqual(ids(home.unread), ["done"])
        XCTAssertTrue(home.needsYou.isEmpty, "稍后提醒的不打扰")
        XCTAssertEqual(ids(home.active), ["run"])
        let filtered = build(input, book: book, only: ["run"])
        XCTAssertTrue(filtered.unread.isEmpty)
        XCTAssertEqual(ids(filtered.active), ["run"])
    }

    func testOfflineComputerNeverAsksForYou() {
        var input = source([card("w", status: "waitingInput")])
        input.online = false
        let home = build(input)
        XCTAssertTrue(home.needsYou.isEmpty)
        XCTAssertEqual(home.idle.first?.state, .offline)
    }

    func testDirectoryNamedTabUsesTheTaskTitle() {
        let entry = SessionIndexEntry(sessionId: "r", cliTool: "claude", cwd: "/w/app", workspaceName: nil,
                                      firstPrompt: "", title: "修登录", lastSummary: "", mtimeMs: 0)
        let generic = card("s", "app", project: "app")
        let row = SessionRow(computerId: "c", entry: entry, title: "修登录", live: generic)
        XCTAssertEqual(SessionHome.title(generic, row: row), "修登录")
        XCTAssertEqual(SessionHome.title(card("s", "我起的名", project: "app"), row: row), "我起的名")
    }

    /// 镜像为了简洁藏起来的会话只要还活着，首页就要有它。
    func testHiddenLiveSessionsStillShowOnHome() {
        let shown = card("shown"), hidden = card("hidden", status: "idle")
        var state = MirrorState()
        state.groups = [MirrorGroup(kind: .layout, title: "布局1", cards: [shown])]
        let groups = mirrorHomeGroups(state: state, liveCards: [shown, hidden])
        XCTAssertEqual(groups.flatMap(\.cards).map(\.sessionId), ["shown", "hidden"])
        XCTAssertEqual(groups.last?.kind, .orphan)
        let home = build(source(groups.flatMap(\.cards)))
        XCTAssertEqual(ids(home.idle), ["hidden"])
        // 已有「未归入布局」分组：并进去，不另起一组
        state.groups.append(MirrorGroup(kind: .orphan, title: "未归入布局", cards: [card("o")]))
        XCTAssertEqual(mirrorHomeGroups(state: state, liveCards: [shown, hidden, card("o")]).map(\.cards.count), [1, 2])
    }

    /// 手机上新建的对话 / Bot 没有桌面标签，带着 worker 时一样是 leader。
    func testChatsWithoutDesktopTabKeepTheirCrown() {
        for chatId in ["phone-chat", "bot-1"] {
            let worker = card("w1")
            let chat = AcpChatSummary(chatId: chatId, engineId: "claude", title: "总控", status: "ready")
            let task = TaskBindingSummary(id: "b", title: "w1", sessionId: "w1", status: "running",
                                          updatedAt: "2026-12-01T11:00:00Z", parentChatId: chatId)
            let index = OrchestrationResolver.resolve(bindings: [task], cards: orchestrationCards([worker], chats: [chat]),
                                                      now: now)
            var input = SessionHome.Source(computerId: "c", cards: [worker], orchestration: index)
            input.chats = [chat]
            let home = build(input)
            XCTAssertEqual(home.teams.map(\.title), ["总控"], chatId)
            XCTAssertEqual(home.teams.first?.leader?.sessionId, chatId)
            XCTAssertTrue(home.active.isEmpty && home.idle.isEmpty, chatId)
        }
        // 已退出的对话不补
        XCTAssertTrue(orchestrationCards([], chats: [AcpChatSummary(chatId: "x", engineId: "claude", status: "exited")]).isEmpty)
    }
}
