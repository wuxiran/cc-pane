import XCTest
@testable import CCPanes

/// 收藏对话：按 CLI 对话 id 记、持久化、映射回会话行（活的挂会话卡，索引没了用快照）。
@MainActor
final class FavoriteConversationsTests: XCTestCase {
    private func entry(_ id: String, cli: String = "claude", title: String = "修登录", cwd: String = "/w/app") -> SessionIndexEntry {
        SessionIndexEntry(sessionId: id, cliTool: cli, cwd: cwd, projectName: "app", workspaceName: "W",
                          firstPrompt: "", title: title, mtimeMs: 1000)
    }

    private func row(_ id: String, cli: String = "claude", computer: String = "c1", title: String = "修登录") -> SessionRow {
        SessionRow(computerId: computer, entry: entry(id, cli: cli, title: title), title: title, live: nil)
    }

    private func card(_ pty: String, resume: String?) -> MirrorCard {
        var card = MirrorCard(sessionId: pty, title: pty, info: SessionInfo(sessionId: pty, status: "active"))
        if let resume { card.tab = LayoutTabMeta(tabId: "tab-" + pty, resumeId: resume) }
        return card
    }

    func testFromRowUsesResumeIdNotPty() throws {
        let favorite = try XCTUnwrap(FavoriteConversation(row: row("r-1")))
        XCTAssertEqual(favorite.resumeId, "r-1")
        XCTAssertEqual(favorite.cliTool, "claude")
        XCTAssertEqual(favorite.cwd, "/w/app")
        XCTAssertEqual(favorite.title, "修登录")
        XCTAssertEqual(favorite.id, "claude|r-1")
        XCTAssertNil(FavoriteConversation(row: row("r-2", cli: "none")), "shell 会话没有对话可续接")
        XCTAssertNil(FavoriteConversation(row: row("new")), "\"new\" 不是对话 id")
    }

    func testFromTerminalMetaNeedsResumeIdAndCwd() {
        XCTAssertNil(FavoriteConversation(meta: SessionShareMeta(cliTool: "claude", cwd: "/p"), computerId: "c1", title: "t"))
        let favorite = FavoriteConversation(meta: SessionShareMeta(resumeId: "abc", cliTool: "codex", projectPath: "/p/x"),
                                            computerId: "c1", title: "")
        XCTAssertEqual(favorite?.cwd, "/p/x", "没有工作目录时用项目路径")
        XCTAssertEqual(favorite?.title, "x", "没有标题时用目录名")
    }

    func testBookToggleAndUpdateKeepsOrder() throws {
        var book = FavoriteBook()
        let a = try XCTUnwrap(FavoriteConversation(row: row("a"), now: Date(timeIntervalSince1970: 1)))
        let b = try XCTUnwrap(FavoriteConversation(row: row("b"), now: Date(timeIntervalSince1970: 2)))
        XCTAssertTrue(book.toggle(a))
        XCTAssertTrue(book.toggle(b))
        XCTAssertEqual(book.items.map(\.resumeId), ["b", "a"], "新收藏在前")
        var renamed = a
        renamed.title = "新标题"
        renamed.addedAt = Date(timeIntervalSince1970: 99)
        book.add(renamed)
        XCTAssertEqual(book.items.map(\.resumeId), ["b", "a"], "已收藏的只更新信息")
        XCTAssertEqual(book.items[1].title, "新标题")
        XCTAssertEqual(book.items[1].addedAt, Date(timeIntervalSince1970: 1))
        XCTAssertFalse(book.toggle(a))
        XCTAssertEqual(book.items.map(\.resumeId), ["b"])
    }

    func testStorePersists() throws {
        let defaults = try XCTUnwrap(UserDefaults(suiteName: "fav-\(UUID().uuidString)"))
        let store = FavoriteStore(defaults: defaults)
        let favorite = try XCTUnwrap(FavoriteConversation(row: row("a")))
        store.add(favorite)
        XCTAssertTrue(store.isFavorite(row("a")))
        XCTAssertFalse(store.isFavorite(row("b")))
        let reopened = FavoriteStore(defaults: defaults)
        XCTAssertEqual(reopened.items, [favorite], "重开 App 还在")
        reopened.remove(favorite.id)
        XCTAssertTrue(FavoriteStore(defaults: defaults).items.isEmpty)
    }

    func testFavoriteRowsPreferIndexAndAttachLiveCard() throws {
        let indexed = row("a", title: "电脑上的新标题")
        let gone = try XCTUnwrap(FavoriteConversation(row: row("gone", title: "快照标题")))
        let a = try XCTUnwrap(FavoriteConversation(row: row("a", title: "旧标题")))
        let live = card("pty-9", resume: "gone")
        let rows = WorkspaceHome.favoriteRows([a, gone], rows: [indexed],
                                              liveByComputer: ["c1": ["gone": live]])
        XCTAssertEqual(rows.map(\.title), ["电脑上的新标题", "快照标题"])
        XCTAssertNil(rows[0].live)
        XCTAssertEqual(rows[1].live?.sessionId, "pty-9", "还有终端在跑：点开直接进去，不再续接一份")
        XCTAssertEqual(rows[1].entry.sessionId, "gone", "续接用对话 id")
        XCTAssertEqual(rows[1].entry.cwd, "/w/app")
        XCTAssertEqual(rows[1].resumableTool, .claude)
    }

    func testFavoriteRowsUseLiveCardsByResume() throws {
        // 与「全部历史」续接前复核同一份逻辑：启动记录把 PTY 对到续接 id
        let favorite = try XCTUnwrap(FavoriteConversation(row: row("r-7")))
        let cards = [card("pty-1", resume: nil)]
        let history = [LaunchRecord(projectPath: "/w/app", ptySessionId: "pty-1", resumeSessionId: "r-7")]
        let live = WorkspaceHome.liveCardsByResume(history: history, cards: cards)
        let rows = WorkspaceHome.favoriteRows([favorite], rows: [], liveByComputer: ["c1": live])
        XCTAssertEqual(rows.first?.live?.sessionId, "pty-1")
    }
}
