import XCTest
@testable import CCPanes

/// 终端按键栏：锁住字节映射与布局（Claude Code / Codex 常用组合键必须一键可达）。
final class TerminalKeyBarTests: XCTestCase {
    private func bytes(_ id: String) -> [UInt8]? {
        guard case .send(let b)? = TerminalKeyBarLayout.spec(id)?.action else { return nil }
        return b
    }

    func testControlComboBytes() {
        XCTAssertEqual(bytes("ctrl-c"), [0x03])
        XCTAssertEqual(bytes("shift-tab"), Array("\u{1b}[Z".utf8))
        XCTAssertEqual(bytes("shift-tab"), [0x1b, 0x5b, 0x5a])
        XCTAssertEqual(bytes("ctrl-o"), [0x0f])
        XCTAssertEqual(bytes("ctrl-r"), [0x12])
        XCTAssertEqual(bytes("ctrl-d"), [0x04])
        XCTAssertEqual(bytes("ctrl-l"), [0x0c])
        XCTAssertEqual(bytes("esc"), [0x1b])
        XCTAssertEqual(bytes("tab"), [0x09])
        XCTAssertEqual(bytes("~"), [0x7e])
        XCTAssertEqual(bytes("|"), [0x7c])
        XCTAssertEqual(bytes("/"), [0x2f])
        XCTAssertEqual(bytes("-"), [0x2d])
    }

    func testControlHelper() {
        XCTAssertEqual(TerminalKeyBarLayout.control("a"), 0x01)
        XCTAssertEqual(TerminalKeyBarLayout.control("C"), 0x03)
        XCTAssertEqual(TerminalKeyBarLayout.control("z"), 0x1a)
    }

    func testFunctionKeysMatchXterm() {
        XCTAssertEqual(bytes("f1"), Array("\u{1b}OP".utf8))
        XCTAssertEqual(bytes("f4"), Array("\u{1b}OS".utf8))
        XCTAssertEqual(bytes("f5"), Array("\u{1b}[15~".utf8))
        XCTAssertEqual(bytes("f8"), Array("\u{1b}[19~".utf8))
    }

    func testLayoutPriorities() {
        // ⌃C 固定在左端，任何宽度都不会滚走
        XCTAssertEqual(TerminalKeyBarLayout.leading.map(\.id), ["esc", "ctrl-c"])
        XCTAssertTrue(TerminalKeyBarLayout.spec("ctrl-c")?.emphasized == true)
        // 常用页：组合键排在符号键之前，F 键不在常用页
        let primary = TerminalKeyBarLayout.primary.map(\.id)
        XCTAssertEqual(Array(primary.prefix(4)), ["shift-tab", "ctrl-o", "ctrl-r", "tab"],
                       "iPhone 窄屏不滑动可见的前几个必须是 Claude Code 组合键")
        XCTAssertTrue(primary.contains("ctrl-d") && primary.contains("ctrl-l"))
        XCTAssertFalse(primary.contains { $0.hasPrefix("f") && $0.count <= 3 })
        XCTAssertEqual(primary.last, "panel", "「更多」面板键在最后")
        XCTAssertEqual(TerminalKeyBarLayout.spec("panel")?.action, .panel)
        XCTAssertTrue(primary.contains("more"), "F 键页仍可达")
        // 更多页：F1–F8 + 手势 + 返回
        let more = TerminalKeyBarLayout.more.map(\.id)
        XCTAssertEqual(more.first, "back")
        XCTAssertEqual(more.filter { $0.hasPrefix("f") }, (1...8).map { "f\($0)" })
        XCTAssertTrue(more.contains("touch"))
        // 方向键 + 收键盘固定在右端
        XCTAssertEqual(TerminalKeyBarLayout.trailing.map(\.id), ["left", "down", "up", "right", "hide"])
        XCTAssertEqual(TerminalKeyBarLayout.spec("hide")?.action, .dismissKeyboard)
        XCTAssertEqual(TerminalKeyBarLayout.spec("ctrl")?.action, .ctrlModifier)
    }

    func testIdsAreUnique() {
        let ids = TerminalKeyBarLayout.all.map(\.id)
        XCTAssertEqual(ids.count, Set(ids).count)
        XCTAssertTrue(TerminalKeyBarLayout.all.allSatisfy { !$0.accessibility.isEmpty })
    }

    // MARK: - 粘滞 ctrl 作用到按键栏自己的键

    func testStickyControlFoldsSinglePrintableByte() {
        let apply = TerminalKeyBarLayout.applyingControl
        XCTAssertEqual(apply(Array("/".utf8)), [0x0f])
        XCTAssertEqual(apply(Array("-".utf8)), [0x0d])
        XCTAssertEqual(apply(Array("~".utf8)), [0x1e])
        XCTAssertEqual(apply(Array("|".utf8)), [0x1c])
        XCTAssertEqual(apply(Array("c".utf8)), [0x03])
    }

    func testStickyControlLeavesOtherKeysAlone() {
        let apply = TerminalKeyBarLayout.applyingControl
        XCTAssertEqual(apply([0x1b]), [0x1b], "esc 本身是控制字节")
        XCTAssertEqual(apply([0x03]), [0x03], "⌃C 不会被二次折叠")
        XCTAssertEqual(apply([0x09]), [0x09])
        XCTAssertEqual(apply([0x1b, 0x5b, 0x5a]), [0x1b, 0x5b, 0x5a], "⇧Tab 多字节序列原样发")
        XCTAssertEqual(apply(TerminalKeyBarLayout.functionKey(5)), TerminalKeyBarLayout.functionKey(5))
        XCTAssertEqual(apply([0x7f]), [0x7f])
        XCTAssertEqual(apply([]), [])
    }

    func testControlBadgeShownOnlyWhenCtrlKeyIsOffPage() throws {
        let more = try XCTUnwrap(TerminalKeyBarLayout.spec("more"))
        let back = try XCTUnwrap(TerminalKeyBarLayout.spec("back"))
        let f1 = try XCTUnwrap(TerminalKeyBarLayout.spec("f1"))
        XCTAssertTrue(TerminalKeyBarLayout.showsControlBadge(on: back, page: .more, controlLocked: true),
                      "「更多」页看不到 ctrl 键：在返回键上标出锁定")
        XCTAssertFalse(TerminalKeyBarLayout.showsControlBadge(on: back, page: .more, controlLocked: false))
        XCTAssertFalse(TerminalKeyBarLayout.showsControlBadge(on: more, page: .primary, controlLocked: true),
                       "常用页 ctrl 键自己高亮，不重复标")
        XCTAssertFalse(TerminalKeyBarLayout.showsControlBadge(on: f1, page: .more, controlLocked: true), "只挂在翻页键上")
    }
}
