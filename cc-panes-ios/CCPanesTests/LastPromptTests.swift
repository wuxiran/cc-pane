import XCTest
@testable import CCPanes

/// 会话列表副标题「你：…」：解码、归一、回退，以及不盖住等你处理的状态。
final class LastPromptTests: XCTestCase {
    private func card(_ id: String, title: String? = nil, status: String = "idle", prompt: String?) -> MirrorCard {
        MirrorCard(sessionId: id, title: title ?? id, info: SessionInfo(sessionId: id, status: status, lastPrompt: prompt))
    }

    private func home(_ source: SessionHome.Source) -> SessionHome { SessionHome.build([source], book: .init()) }

    func testLineCollapsesBreaksAndSkipsTitle() {
        XCTAssertEqual(LastPrompt.line(" 修登录\n\n  顺便补测试 ", title: "api"), "你：修登录 顺便补测试")
        XCTAssertNil(LastPrompt.line("修 登录", title: "修\n登录"), "和标题是同一句")
        XCTAssertNil(LastPrompt.line(" \n", title: "api"))
        XCTAssertNil(LastPrompt.line(nil, title: "api"))
    }

    func testOlderComputersWithoutTheFieldStillDecode() throws {
        let decoder = JSONDecoder()
        let old = try decoder.decode(SessionInfo.self, from: Data(#"{"sessionId":"s","status":"idle"}"#.utf8))
        XCTAssertNil(old.lastPrompt)
        let new = try decoder.decode(SessionInfo.self, from: Data(#"{"sessionId":"s","status":"idle","lastPrompt":"修登录"}"#.utf8))
        XCTAssertEqual(new.lastPrompt, "修登录")
        let chat = try decoder.decode(AcpChatSummary.self, from: Data(#"{"chatId":"c","engineId":"claude"}"#.utf8))
        XCTAssertNil(chat.lastPromptLine)
        let newChat = try decoder.decode(AcpChatSummary.self,
                                         from: Data(#"{"chatId":"c","engineId":"claude","lastPrompt":"继续"}"#.utf8))
        XCTAssertEqual(newChat.lastPromptLine, "你：继续")
    }

    func testHomeSubtitlePrefersYourWordsAndFallsBack() {
        let entry = SessionIndexEntry(sessionId: "r", cliTool: "claude", cwd: "/w/app", title: "t", lastSummary: "改了三个文件")
        func subtitle(_ prompt: String?) -> String? {
            let card = card("s", status: "waitingInput", prompt: prompt)
            let row = SessionRow(computerId: "c", entry: entry, title: "t", live: card)
            let session = home(.init(computerId: "c", cards: [card], rows: [row])).needsYou.first
            XCTAssertEqual(session?.state, .waiting, "等你处理的状态照样在")
            return session?.subtitle
        }
        XCTAssertEqual(subtitle("继续"), "你：继续")
        XCTAssertEqual(subtitle(nil), "改了三个文件")
    }

    func testChatsShowYourWordsAndKeepApproval() {
        let chats = [AcpChatSummary(chatId: "a", engineId: "claude", title: "对话", pendingPermissions: 1, lastPrompt: "跑测试")]
        let session = home(.init(computerId: "c", chats: chats)).needsYou.first
        XCTAssertEqual(session?.subtitle, "你：跑测试")
        XCTAssertEqual(session?.state, .approval)
    }

    func testWorkerPromptIsNotShownAsYours() {
        var session = HomeSession(computerId: "c", kind: .card(card("w", prompt: "x")), title: "w", detail: "进展",
                                  lastPrompt: "你：派的活", state: .waiting)
        XCTAssertEqual(session.subtitle, "你：派的活")
        session.leaderTitle = "负责人"
        XCTAssertEqual(session.subtitle, "进展")
    }

    func testSearchFindsTheLastPrompt() {
        let corpus = UnifiedSearch.Corpus(computers: [.init(
            tag: .init(id: "m", name: "Mac"),
            chats: [AcpChatSummary(chatId: "a", engineId: "claude", title: "对话", lastPrompt: "修登录")],
            mirror: [MirrorGroup(kind: .layout, title: "布局", cards: [card("s", prompt: "登录加限流")])])])
        XCTAssertEqual(UnifiedSearch.results("登录", in: corpus).map(\.kind), [.chats, .terminals])
    }
}
