import XCTest
@testable import CCPanesPad

/// iPad 布局条：快照 → 条上布局（桌面顺序、空布局、星标跳过、绑定、类型计数）、分组、高亮判定、⌘⌥n。
final class LayoutBarModelTests: XCTestCase {
    private func mockState() -> MirrorState {
        buildMirrorState(snapshot: MirrorFixture.snapshot(), running: MirrorFixture.sessions(),
                         localLaunches: [:], chats: MirrorFixture.chats(), now: .now)
    }

    private func items() -> [LayoutBarItem] { LayoutBar.items(mockState(), computerId: "mac") }

    // MARK: - 数据映射

    func testItemsKeepDesktopOrderAndIncludeEmptyLayouts() {
        let items = items()
        // 镜像组把桌面当前布局提前、且没有空布局；布局条保持桌面原顺序并列出空布局
        XCTAssertEqual(items.map(\.id), ["L-main", "L-agent", "L-api", "L-docs", "L-notes", "L-ios", "L-infra",
                                         "L-review", "L-scratch", "L-empty"])
        let empty = try? XCTUnwrap(items.last)
        XCTAssertNil(empty?.status)
        XCTAssertEqual(empty?.canOpen, false)
        XCTAssertEqual(items.filter(\.info.isCurrent).map(\.id), ["L-main"])
    }

    func testStatusAndTypeCountsJoinMirrorGroup() throws {
        let main = try XCTUnwrap(items().first { $0.id == "L-main" })
        XCTAssertEqual(main.status?.waitingInput, 1)
        XCTAssertEqual(main.status?.running, 1)
        XCTAssertEqual(main.status?.idle, 1)
        // 三个终端 + 一个浏览器标签：各桁之和 = 标签总数
        XCTAssertEqual(main.info.typeCounts, LayoutTypeCounts(terminal: 3, browser: 1))
        XCTAssertEqual(main.info.typeCounts.total, 4)
        XCTAssertEqual(main.deckItems.map(\.targetId), ["s-wait", "s-run", "s-idle"])
        XCTAssertEqual(Set(main.deckItems.map(\.computerId)), ["mac"])
        // agent-chat 归终端桁
        let agent = try XCTUnwrap(items().first { $0.id == "L-agent" })
        XCTAssertEqual(agent.info.typeCounts, LayoutTypeCounts(terminal: 4))
    }

    func testStarredSkippedAndWorkspaceBinding() {
        let derived = LayoutTab(id: "t", title: "x", projectPath: "/p", sessionId: "s")
        var withWorkspace = derived
        withWorkspace.workspaceName = " infra "
        let snapshot = LayoutSnapshot(currentLayoutId: "b", layouts: [
            LayoutEntry(id: "star", name: "星标", kind: "starred", rootPane: .panel(id: "p0", activeTabId: nil, tabs: [derived])),
            LayoutEntry(id: "a", name: "A", rootPane: .panel(id: "p1", activeTabId: nil, tabs: [withWorkspace])),
            LayoutEntry(id: "b", name: "B", rootPane: .panel(id: "p2", activeTabId: nil, tabs: [withWorkspace]),
                        workspaceName: "cc-pane"),
            LayoutEntry(id: "c", name: "C", rootPane: nil),
            LayoutEntry(id: "", name: "坏条目", rootPane: nil),
        ])
        let infos = desktopLayoutInfos(snapshot)
        XCTAssertEqual(infos.map(\.id), ["a", "b", "c"])
        XCTAssertEqual(infos[0].workspace, LayoutWorkspaceBinding(name: "infra", manual: false))
        XCTAssertEqual(infos[1].workspace, LayoutWorkspaceBinding(name: "cc-pane", manual: true), "手动绑定优先")
        XCTAssertNil(infos[2].workspace)
        XCTAssertEqual(infos.map(\.isCurrent), [false, true, false])
    }

    // MARK: - 分组

    func testEntriesGroupContiguouslyAndCollapse() {
        let items = items()
        let ids: ([LayoutBarEntry]) -> [String] = { $0.map(\.id) }
        XCTAssertEqual(ids(LayoutBar.entries(items, collapsed: [], showingId: nil)), [
            "group:cc-pane", "layout:L-main", "layout:L-agent", "layout:L-review",
            "group:infra", "layout:L-api", "layout:L-infra",
            "layout:L-docs", "layout:L-notes", "layout:L-ios", "layout:L-scratch", "layout:L-empty",
        ])
        // 折叠的组只剩组头；正在显示的布局仍紧跟组头
        XCTAssertEqual(ids(LayoutBar.entries(items, collapsed: ["cc-pane", "infra"], showingId: "L-agent")), [
            "group:cc-pane", "layout:L-agent", "group:infra",
            "layout:L-docs", "layout:L-notes", "layout:L-ios", "layout:L-scratch", "layout:L-empty",
        ])
        let sections = LayoutBar.sections(items)
        XCTAssertEqual(sections.map(\.key), ["cc-pane", "infra", nil])
        XCTAssertEqual(sections.last?.members.count, 5)
    }

    func testCollapsedGroupUrgentStatus() throws {
        guard case .group(let infra) = try XCTUnwrap(LayoutBar.entries(items(), collapsed: [], showingId: nil)
            .first(where: { $0.id == "group:infra" })) else { return XCTFail("应有 infra 组") }
        // s-web / s-k8s 两个等授权，没有出错
        XCTAssertEqual(infra.urgent?.status, .waitingInput)
        XCTAssertEqual(infra.urgent?.count, 2)
    }

    // MARK: - 高亮

    func testShowingFollowsWhatTheBenchDisplays() throws {
        let items = items()
        let infra = try XCTUnwrap(items.first { $0.id == "L-infra" })
        var bench = WorkbenchState()
        XCTAssertNil(LayoutBar.showingId(items, in: bench))
        bench.mirror(infra.deckItems)
        XCTAssertEqual(LayoutBar.showingId(items, in: bench), "L-infra")
        // 换掉一格的内容 → 不再是这个布局
        bench.open(DeckItem(kind: .terminal, targetId: "s-notes", title: "notes", computerId: "mac"))
        XCTAssertNil(LayoutBar.showingId(items, in: bench))
        // 空布局永不高亮
        let empty = try XCTUnwrap(items.last)
        XCTAssertFalse(LayoutBar.isShowing(empty, in: WorkbenchState()))
    }

    func testShortcutTargetsByBarOrder() {
        let items = items()
        XCTAssertEqual(LayoutBar.shortcutTarget(items, number: 1)?.id, "L-main")
        XCTAssertEqual(LayoutBar.shortcutTarget(items, number: 3)?.id, "L-api")
        XCTAssertNil(LayoutBar.shortcutTarget(items, number: 0))
        XCTAssertNil(LayoutBar.shortcutTarget(items, number: 11))
    }

    func testCollapsedGroupsPrefRoundTrip() {
        XCTAssertEqual(LayoutBarPrefs.decodeGroups(LayoutBarPrefs.encodeGroups(["b", "a"])), ["a", "b"])
        XCTAssertEqual(LayoutBarPrefs.decodeGroups(""), [])
    }
}
