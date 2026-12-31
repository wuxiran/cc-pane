import XCTest
@testable import CCPanes

/// 工作空间切换：选择的存取、菜单内容与排序、首页按工作空间收窄。
final class WorkspaceSwitcherTests: XCTestCase {
    private func workspaces() throws -> [Workspace] {
        try JSONDecoder().decode([Workspace].self, from: Data("""
        [{"id":"a","name":"alpha","projects":[{"id":"p1","path":"/code/alpha"}]},
         {"id":"b","name":"beta","pinned":true,"projects":[{"id":"p2","path":"/code/beta"}]},
         {"id":"c","name":"gamma","path":"/code/gamma","projects":[]},
         {"id":"d","name":"empty","projects":[]}]
        """.utf8))
    }

    private func card(_ id: String, path: String?, status: String = "active", workspace: String? = nil) -> MirrorCard {
        var card = MirrorCard(sessionId: id, title: id, info: SessionInfo(sessionId: id, status: status))
        card.projectPath = path
        card.workspaceName = workspace
        return card
    }

    private func row(_ id: String, cwd: String, at: Int64 = 0, live: MirrorCard? = nil) -> SessionRow {
        let entry = SessionIndexEntry(sessionId: id, cliTool: "claude", cwd: cwd, title: id, mtimeMs: at)
        return SessionRow(computerId: "mac", entry: entry, title: id, live: live)
    }

    func testScopeRoundTripsAndRejectsGarbage() {
        let scope = WorkspaceScope(computerId: "mac", workspaceId: "w|1")
        XCTAssertEqual(WorkspaceScope(raw: scope.raw), scope)
        XCTAssertNil(WorkspaceScope(raw: ""))
        XCTAssertNil(WorkspaceScope(raw: "mac"))
        XCTAssertNil(WorkspaceScope(raw: "mac|"))
        XCTAssertNil(WorkspaceScope(raw: "|w"))
    }

    func testChoicesPutPinnedFirstThenRecentAndSkipEmptyWorkspaces() throws {
        let choices = WorkspaceHome.choices(computerId: "mac", workspaces: try workspaces(),
                                            rows: [row("r", cwd: "/code/gamma/sub", at: 50)], history: [], cards: [])
        XCTAssertEqual(choices.map(\.workspace.id), ["b", "c", "a"])
        XCTAssertEqual(choices.first?.scope, WorkspaceScope(computerId: "mac", workspaceId: "b"))
    }

    func testChoiceSummaryCountsOnlyLiveSessionsOfThatWorkspace() throws {
        let cards = [card("1", path: "/code/alpha/x"), card("2", path: "/code/alpha", status: "exited"),
                     card("3", path: "/elsewhere", workspace: "beta"), card("4", path: "/code/alphabet")]
        let choices = WorkspaceHome.choices(computerId: "mac", workspaces: try workspaces(), rows: [], history: [],
                                            cards: cards)
        let summary = Dictionary(uniqueKeysWithValues: choices.map { ($0.workspace.id, $0.summary) })
        XCTAssertFalse(summary["a"]!.isEmpty)
        XCTAssertTrue(summary["a"]!.hasPrefix("1 "))
        XCTAssertTrue(summary["b"]!.hasPrefix("1 "))
        XCTAssertEqual(summary["c"], "")
    }

    func testScopedSourceKeepsOnlyThatWorkspace() throws {
        let alpha = try workspaces()[0]
        let orphan = card("live-row", path: nil)
        let source = SessionHome.Source(
            computerId: "mac",
            cards: [card("in", path: "/code/alpha"), card("out", path: "/code/beta"), orphan,
                    card("named", path: "/tmp", workspace: "alpha")],
            chatHistory: [AcpHistoryEntry(acpSessionId: "h1", engineId: "claude", cwd: "/code/alpha/x", title: "t"),
                          AcpHistoryEntry(acpSessionId: "h2", engineId: "claude", cwd: "/code/beta", title: "t")],
            rows: [row("a", cwd: "/code/alpha"), row("b", cwd: "/code/beta"),
                   row("c", cwd: "/code/alpha/deep", live: orphan)])
        let scoped = source.scoped(to: alpha)
        XCTAssertEqual(scoped.rows.map(\.entry.sessionId), ["a", "c"])
        XCTAssertEqual(scoped.cards.map(\.sessionId), ["in", "live-row", "named"])
        XCTAssertEqual(scoped.chatHistory.map(\.acpSessionId), ["h1"])
    }

    func testScopedHomeListsOnlyThatWorkspaceIncludingRecent() throws {
        let alpha = try workspaces()[0]
        let source = SessionHome.Source(
            computerId: "mac", cards: [card("in", path: "/code/alpha"), card("out", path: "/code/beta")],
            rows: [row("a", cwd: "/code/alpha"), row("b", cwd: "/code/beta")])
        let home = SessionHome.build([source.scoped(to: alpha)], book: SessionMarkBook())
        let live = (home.needsYou + home.unread + home.active + home.idle).map(\.sessionId)
        XCTAssertEqual(live, ["in"])
        XCTAssertEqual(home.recent.map(\.id), ["mac|a"])
    }

    func testDrawerShowsTheFirstFewAndAlwaysTheSelectedOne() throws {
        let json = "[" + (0..<12).map { #"{"id":"w\#($0)","name":"w\#($0)","projects":[]}"# }.joined(separator: ",") + "]"
        let all = try JSONDecoder().decode([Workspace].self, from: Data(json.utf8)).map {
            WorkspaceChoice(computerId: "mac", workspace: $0, summary: "")
        }
        XCTAssertEqual(HomeDrawer.shown(all, selected: nil, limit: 4).map(\.workspace.id), ["w0", "w1", "w2", "w3"])
        let far = WorkspaceScope(computerId: "mac", workspaceId: "w9")
        XCTAssertEqual(HomeDrawer.shown(all, selected: far, limit: 4).map(\.workspace.id), ["w0", "w1", "w2", "w9"])
        let near = WorkspaceScope(computerId: "mac", workspaceId: "w1")
        XCTAssertEqual(HomeDrawer.shown(all, selected: near, limit: 4).count, 4)
        XCTAssertEqual(HomeDrawer.shown(Array(all.prefix(2)), selected: nil, limit: 4).count, 2)
    }
}
