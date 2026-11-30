import CoreGraphics
import SwiftUI
import XCTest
@testable import CCPanesPad

/// iPad 工作台：标签 / 分屏 / 焦点状态逻辑 + 键盘命令路由 + 持久化。
final class WorkbenchStateTests: XCTestCase {
    private func term(_ id: String, _ computer: String = "m") -> DeckItem {
        DeckItem(terminal: TerminalRoute(sessionId: id, title: id, computerId: computer))
    }

    private func targets(_ bench: WorkbenchState) -> [String?] {
        bench.cells.indices.map { bench.tab(inCell: $0)?.item.targetId }
    }

    func testOpenDedupesAndReplacesFocusedCell() {
        var bench = WorkbenchState()
        bench.open(term("a"))
        bench.open(term("b"))
        XCTAssertEqual(bench.tabs.map(\.item.targetId), ["a", "b"], "两个标签")
        XCTAssertEqual(targets(bench), ["b"], "单屏：聚焦格换成新开的")
        bench.open(DeckItem(terminal: TerminalRoute(sessionId: "a", title: "新标题", computerId: "")))
        XCTAssertEqual(bench.tabs.count, 2, "同目标不重复开标签")
        XCTAssertEqual(bench.activeTab?.item.title, "新标题")
        XCTAssertEqual(bench.activeTab?.item.computerId, "m", "已知电脑不被空值覆盖")
    }

    func testSplitFillsAndShrinksKeepingFocus() {
        var bench = WorkbenchState()
        ["a", "b", "c"].forEach { bench.open(term($0)) }
        bench.setSplit(.four)
        XCTAssertEqual(targets(bench), ["c", "a", "b", nil], "新格用还没显示的标签依次补")
        bench.focus(cell: 2)
        bench.setSplit(.two)
        XCTAssertEqual(targets(bench), ["c", "b"], "聚焦格超出范围时挪进最后一格")
        XCTAssertEqual(bench.focusedCell, 1)
        bench.setSplit(.one)
        XCTAssertEqual(targets(bench), ["b"])
    }

    func testOpenBesideSplitsSingleScreen() {
        var bench = WorkbenchState()
        bench.open(term("a"))
        bench.open(term("b"), placement: .beside)
        XCTAssertEqual(bench.split, .two)
        XCTAssertEqual(targets(bench), ["a", "b"])
        XCTAssertEqual(bench.focusedCell, 1)
        bench.open(term("a"))
        XCTAssertEqual(bench.focusedCell, 0, "已在别的格显示：只切焦点")
        XCTAssertEqual(targets(bench), ["a", "b"])
    }

    func testCloseTabBackfillsWithNeighbour() {
        var bench = WorkbenchState()
        ["a", "b", "c", "d"].forEach { bench.open(term($0)) }
        bench.setSplit(.two) // [d, a]
        bench.focus(cell: 0)
        bench.perform(.closeTab)
        XCTAssertEqual(bench.tabs.map(\.item.targetId), ["a", "b", "c"])
        XCTAssertEqual(targets(bench), ["c", "a"], "右边没有了取左邻，跳过已在别格显示的")
        bench.closeTab(bench.tabs[0].id) // 关掉 a
        XCTAssertEqual(targets(bench), ["c", "b"])
        bench.closeTab(bench.tabs[0].id)
        bench.closeTab(bench.tabs[0].id)
        XCTAssertEqual(targets(bench), [nil, nil], "没有可补的留空")
        XCTAssertFalse(bench.canPerform(.closeTab))
    }

    func testKeyboardRouting() {
        var bench = WorkbenchState()
        ["a", "b", "c"].forEach { bench.open(term($0)) }
        XCTAssertFalse(bench.canPerform(.nextCell), "单屏不能切格")
        bench.perform(.split(.two))
        bench.perform(.nextCell)
        XCTAssertEqual(bench.focusedCell, 1)
        XCTAssertEqual(bench.keyboardFocusSerial(forCell: 1), 1, "键盘切格请求键盘")
        bench.consumeKeyboardFocus(serial: 1)
        XCTAssertEqual(bench.keyboardFocusSerial(forCell: 1), 0)
        bench.perform(.previousCell)
        XCTAssertEqual(bench.focusedCell, 0)
        bench.focus(cell: 1)
        XCTAssertEqual(bench.keyboardFocusSerial(forCell: 1), 0, "点按切格不请求键盘、并作废未消费的请求")

        bench.perform(.selectTab(1)) // b 不在任何格 → 放进聚焦格 1
        XCTAssertEqual(targets(bench), ["c", "b"])
        bench.perform(.selectTab(0)) // a 不在格 → 放进聚焦格
        XCTAssertEqual(bench.activeTab?.item.targetId, "a")
        XCTAssertFalse(bench.canPerform(.selectTab(5)))
        bench.perform(.selectTab(5))
        XCTAssertEqual(bench.activeTab?.item.targetId, "a", "越界 ⌘6 无动作")

        XCTAssertEqual(bench.perform(.newSession), .newSession)
        XCTAssertEqual(bench.perform(.commandPalette), .palette)
        XCTAssertNil(bench.perform(.toggleSidebar))
        XCTAssertFalse(bench.sidebarVisible)
    }

    func testKeyBindingsAreCommandOnlyAndUnique() {
        let keys = WorkbenchKeyBinding.all.map(\.key)
        XCTAssertEqual(Set(keys).count, keys.count, "按键不重复")
        XCTAssertEqual(WorkbenchKeyBinding.command(forKey: "t"), .newSession)
        XCTAssertEqual(WorkbenchKeyBinding.command(forKey: "w"), .closeTab)
        XCTAssertEqual(WorkbenchKeyBinding.command(forKey: "["), .previousCell)
        XCTAssertEqual(WorkbenchKeyBinding.command(forKey: "]"), .nextCell)
        XCTAssertEqual(WorkbenchKeyBinding.command(forKey: "\\"), .toggleSidebar)
        XCTAssertEqual(WorkbenchKeyBinding.command(forKey: "k"), .commandPalette)
        for n in 1...9 {
            XCTAssertEqual(WorkbenchKeyBinding.command(forKey: Character(String(n))), .selectTab(n - 1))
        }
        XCTAssertNil(WorkbenchKeyBinding.binding(for: .split(.four)), "分屏走菜单 / 分段控件，不占 ⌘ 键")
    }

    func testPersistenceSkipsTransientRequests() throws {
        var bench = WorkbenchState()
        ["a", "b"].forEach { bench.open(term($0)) }
        bench.setSplit(.two)
        bench.perform(.nextCell)
        bench.sidebarVisible = false
        bench.computerId = "m"
        XCTAssertNotNil(bench.keyboardFocusRequest)
        let restored = try XCTUnwrap(WorkbenchState.decode(bench.encoded))
        XCTAssertEqual(restored.tabs, bench.tabs)
        XCTAssertEqual(restored.cells, bench.cells)
        XCTAssertEqual(restored.focusedCell, bench.focusedCell)
        XCTAssertFalse(restored.sidebarVisible)
        XCTAssertEqual(restored.computerId, "m")
        XCTAssertNil(restored.keyboardFocusRequest, "键盘请求是一次性的，恢复窗口时不抢焦点")
        XCTAssertFalse(bench.encoded.contains("keyboard"))
        XCTAssertNil(WorkbenchState.decode(""))
        XCTAssertNil(WorkbenchState.decode("{bad"))
    }

    /// 活动栏「工作空间 / 联系人 / 设备」切换侧栏面板（桌面 toggleView）；跳转入口只展开不收起。
    func testSidebarViewSwitching() throws {
        var bench = WorkbenchState()
        XCTAssertEqual(bench.sidebarView, .explorer)
        XCTAssertTrue(bench.sidebarPanelOpen)
        bench.toggleSidebarView(.devices)
        XCTAssertEqual(bench.sidebarView, .devices, "点别的视图 = 切换，不收起")
        XCTAssertTrue(bench.sidebarPanelOpen)
        bench.toggleSidebarView(.devices)
        XCTAssertFalse(bench.sidebarPanelOpen, "点当前视图 = 收起面板")
        XCTAssertEqual(bench.sidebarView, .devices)
        bench.toggleSidebarView(.devices)
        XCTAssertTrue(bench.sidebarPanelOpen, "再点 = 展开")
        bench.toggleSidebarView(.contacts)
        XCTAssertEqual(bench.sidebarView, .contacts)

        bench.sidebarVisible = false
        bench.toggleSidebarView(.contacts)
        XCTAssertTrue(bench.sidebarVisible, "侧栏整体隐藏时点同一视图 = 呼出，而不是收起")
        XCTAssertTrue(bench.sidebarPanelOpen)

        bench.toggleSidebarView(.contacts)
        bench.sidebarVisible = false
        bench.showSidebarView(.devices)
        XCTAssertEqual(bench.sidebarView, .devices, "「管理电脑」直接落到设备视图")
        XCTAssertTrue(bench.sidebarVisible && bench.sidebarPanelOpen)
        bench.showSidebarView(.devices)
        XCTAssertTrue(bench.sidebarPanelOpen, "跳转入口重复触发也不收起")

        bench.toggleSidebarView(.devices)
        let restored = try XCTUnwrap(WorkbenchState.decode(bench.encoded))
        XCTAssertEqual(restored.sidebarView, .devices, "面板视图随窗口恢复")
        XCTAssertFalse(restored.sidebarPanelOpen)
        let legacy = try XCTUnwrap(WorkbenchState.decode(#"{"sidebarView":"ssh"}"#))
        XCTAssertEqual(legacy.sidebarView, .explorer, "未知视图回落到工作空间")
        XCTAssertTrue(legacy.sidebarPanelOpen)
    }

    func testDecodeNormalizesBrokenState() throws {
        let tab = WorkbenchTab(item: term("a"))
        let json = """
        {"tabs":[\(String(decoding: try JSONEncoder().encode(tab), as: UTF8.self))],"split":4,
         "cells":["\(tab.id.uuidString)","\(tab.id.uuidString)","\(UUID().uuidString)"],"focusedCell":9}
        """
        let bench = try XCTUnwrap(WorkbenchState.decode(json))
        XCTAssertEqual(bench.cells.count, 4, "格数补齐到分屏数")
        XCTAssertEqual(targets(bench), ["a", nil, nil, nil], "重复 / 不存在的标签清掉")
        XCTAssertEqual(bench.focusedCell, 3)
    }

    func testSplitFrames() {
        let wide = SplitLayout.two.frames(in: CGRect(x: 0, y: 0, width: 1000, height: 700), spacing: 10)
        XCTAssertEqual(wide.map(\.width), [495, 495], "横向宽区域左右排")
        let tall = SplitLayout.two.frames(in: CGRect(x: 0, y: 0, width: 800, height: 1100), spacing: 10)
        XCTAssertEqual(tall.map(\.height), [545, 545], "竖向上下排")
        let four = SplitLayout.four.frames(in: CGRect(x: 0, y: 0, width: 810, height: 610), spacing: 10)
        XCTAssertEqual(four.map(\.origin), [CGPoint(x: 0, y: 0), CGPoint(x: 410, y: 0),
                                            CGPoint(x: 0, y: 310), CGPoint(x: 410, y: 310)])
    }

    // MARK: - 标签重命名 / 关闭其他

    func testRenamePersistsAndClears() throws {
        var bench = WorkbenchState()
        ["a", "b"].forEach { bench.open(term($0)) }
        let id = bench.tabs[0].id
        bench.rename(id, to: "  构建机  ")
        XCTAssertEqual(bench.tabs[0].customTitle, "构建机", "去首尾空白")
        let restored = try XCTUnwrap(WorkbenchState.decode(bench.encoded))
        XCTAssertEqual(restored.tabs[0].customTitle, "构建机", "重命名随窗口恢复")
        XCTAssertNil(restored.tabs[1].customTitle)
        bench.open(DeckItem(terminal: TerminalRoute(sessionId: "a", title: "会话新标题", computerId: "m")))
        XCTAssertEqual(bench.tabs[0].customTitle, "构建机", "会话标题更新不覆盖手动标题")
        bench.rename(id, to: String(repeating: "x", count: 200))
        XCTAssertEqual(bench.tabs[0].customTitle?.count, WorkbenchState.maxTitleLength)
        bench.rename(id, to: "   ")
        XCTAssertNil(bench.tabs[0].customTitle, "清空 = 恢复跟随会话标题")
        bench.rename(UUID(), to: "x")
        XCTAssertEqual(bench.tabs.compactMap(\.customTitle), [])
    }

    func testDecodesTabsWithoutCustomTitle() throws {
        let json = """
        {"tabs":[{"id":"\(UUID().uuidString)","item":\(String(decoding: try JSONEncoder().encode(term("a")), as: UTF8.self))}]}
        """
        let bench = try XCTUnwrap(WorkbenchState.decode(json), "旧版本存的状态（无 customTitle）照常恢复")
        XCTAssertNil(bench.tabs.first?.customTitle)
    }

    func testCloseOthersAndSides() {
        var bench = WorkbenchState()
        ["a", "b", "c", "d"].forEach { bench.open(term($0)) }
        let b = bench.tabs[1].id
        bench.closeTabs(besides: b, toLeft: true)
        XCTAssertEqual(bench.tabs.map(\.item.targetId), ["b", "c", "d"])
        bench.closeTabs(besides: b, toLeft: false)
        XCTAssertEqual(bench.tabs.map(\.item.targetId), ["b"])
        ["e", "f"].forEach { bench.open(term($0)) }
        bench.setSplit(.two)
        bench.closeOtherTabs(keeping: b)
        XCTAssertEqual(bench.tabs.map(\.item.targetId), ["b"])
        XCTAssertEqual(bench.activeTab?.id, b, "保留的标签获焦")
    }

    // MARK: - 侧栏宽度

    func testSidebarWidthClamp() {
        XCTAssertEqual(SidebarWidth.clamp(100), SidebarWidth.minWidth)
        XCTAssertEqual(SidebarWidth.clamp(999), SidebarWidth.maxWidth)
        XCTAssertEqual(SidebarWidth.clamp(300), 300)
        XCTAssertEqual(SidebarWidth.clamp(.nan), SidebarWidth.defaultWidth)
        XCTAssertEqual(SidebarWidth.clamp(400, window: 800), 320, "不超过窗口宽 40%")
        XCTAssertEqual(SidebarWidth.clamp(400, window: 300), SidebarWidth.minWidth, "窄窗口也保住下限")
        XCTAssertTrue(SidebarWidth.defaultWidth < 300, "默认比原来的 300 窄")
        XCTAssertTrue(SidebarWidth.shouldCollapse(SidebarWidth.minWidth - 61))
        XCTAssertFalse(SidebarWidth.shouldCollapse(SidebarWidth.minWidth - 10))
    }
}
