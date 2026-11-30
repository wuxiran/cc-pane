import XCTest
@testable import CCPanesPad

/// iPad 工作台按桌面布局分屏：Agent 对话标签进窗格（工作台只在 iPad App 里）。
final class WorkbenchMirrorTests: XCTestCase {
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
}
