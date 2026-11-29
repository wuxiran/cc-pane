import CoreGraphics
import SwiftUI
import XCTest
@testable import CCPanes

/// iPad 外壳纯逻辑：分栏判定、分区 ↔ HomeTab、快捷键表、命令分发、窗格组、桌面布局镜像、多窗口轮询归属。
final class IPadShellTests: XCTestCase {
    private func term(_ id: String, _ computer: String = "m") -> DeckItem {
        DeckItem(terminal: TerminalRoute(sessionId: id, title: id, computerId: computer))
    }

    // MARK: - 形态

    func testSplitOnlyOnRegularWidthPad() {
        XCTAssertEqual(HomeLayout.resolve(isPad: true, horizontal: .regular), .split)
        XCTAssertEqual(HomeLayout.resolve(isPad: true, horizontal: .compact), .tabs, "Slide Over / 窄分屏退回 iPhone 布局")
        XCTAssertEqual(HomeLayout.resolve(isPad: false, horizontal: .regular), .tabs, "iPhone Pro Max 横屏保持现状")
        XCTAssertEqual(HomeLayout.resolve(isPad: true, horizontal: nil), .tabs)
    }

    // MARK: - 分区

    func testSectionHomeTabMapping() {
        XCTAssertEqual(IPadSection.local.homeTab, .chat)
        XCTAssertEqual(IPadSection.from(.chat, current: .local), .local, "本机会话 ↔ 对话同属 chat，不跳")
        XCTAssertEqual(IPadSection.from(.terminal, current: .local), .terminal)
        XCTAssertEqual(IPadSection.from(.search, current: .chat), .search)
        for section in IPadSection.allCases {
            XCTAssertEqual(IPadSection.from(section.homeTab, current: section), section)
        }
    }

    func testShortcutDigitsCoverFirstFiveSections() {
        XCTAssertEqual(IPadSection.numbered.map(\.shortcutDigit), [1, 2, 3, 4, 5])
        XCTAssertNil(IPadSection.search.shortcutDigit)
    }

    // MARK: - 快捷键

    func testKeyBindingsAreUniqueCommandOnly() {
        let keys = IPadKeyBinding.all.map { "\($0.key)\($0.shift)" }
        XCTAssertEqual(Set(keys).count, keys.count, "按键不重复")
        let commands = IPadKeyBinding.all.map(\.command)
        XCTAssertEqual(Set(commands).count, commands.count)
        // 只注册可打印字符（配 ⌘）；Esc / Tab / 方向键 / 控制字符一律不注册，终端获焦时直通 PTY
        for binding in IPadKeyBinding.all {
            XCTAssertTrue(binding.key.isASCII && !binding.key.isWhitespace, "\(binding.title)")
            XCTAssertFalse(binding.key.unicodeScalars.contains { CharacterSet.controlCharacters.contains($0) })
        }
        XCTAssertEqual(IPadKeyBinding.binding(for: .search)?.key, "k")
        XCTAssertEqual(IPadKeyBinding.binding(for: .newSession)?.key, "n")
        XCTAssertEqual(IPadKeyBinding.binding(for: .previousPane)?.key, "[")
        XCTAssertEqual(IPadKeyBinding.binding(for: .nextPane)?.key, "]")
        XCTAssertEqual(IPadKeyBinding.binding(for: .closePane)?.key, "w")
        XCTAssertEqual(IPadKeyBinding.binding(for: .section(.workspace))?.key, "4")
    }

    func testCommandDispatch() {
        var shell = IPadShellState()
        shell.perform(.section(.terminal))
        XCTAssertEqual(shell.section, .terminal)
        shell.perform(.search)
        XCTAssertEqual(shell.section, .search)
        XCTAssertEqual(shell.searchFocusRequest, 1)
        shell.perform(.newSession)
        XCTAssertTrue(shell.showNewChat)
        XCTAssertFalse(shell.canPerform(.nextPane), "单格不能切")
        XCTAssertFalse(shell.canPerform(.closePane), "空的单格没有可关的")
        shell.deck.open(term("a"))
        shell.perform(.splitPane)
        XCTAssertEqual(shell.deck.panes.count, 2)
        XCTAssertEqual(shell.deck.focused, 1)
        shell.perform(.previousPane)
        XCTAssertEqual(shell.deck.focused, 0)
        XCTAssertEqual(shell.deck.keyboardFocusRequest?.paneId, shell.deck.panes[0].id, "键盘切窗格要让终端接住键盘")
        shell.perform(.closePane)
        XCTAssertEqual(shell.deck.panes.count, 1)
        XCTAssertNil(shell.deck.panes[0].item, "关掉 a 后剩下的是空格")
    }

    func testShellPersistsSectionAndDeckOnly() {
        var shell = IPadShellState(section: .workspace)
        shell.deck.open(term("a"))
        shell.showNewChat = true
        shell.searchFocusRequest = 3
        let restored = IPadShellState.decode(shell.encoded)
        XCTAssertEqual(restored?.section, .workspace)
        XCTAssertEqual(restored?.deck, shell.deck)
        XCTAssertEqual(restored?.showNewChat, false, "sheet 不随窗口恢复")
        XCTAssertNil(IPadShellState.decode(""))
        XCTAssertNil(IPadShellState.decode("{bad"))
    }

    // MARK: - 键盘焦点请求（一次性、不持久化）

    func testTapFocusDoesNotRequestKeyboard() {
        var deck = DeckState()
        deck.open(term("a"))
        deck.openInNewPane(term("b"))
        deck.focusPrevious()
        let a = deck.panes[0].id, b = deck.panes[1].id
        XCTAssertGreaterThan(deck.keyboardFocusSerial(for: a), 0, "键盘切到 a：a 接住键盘")
        XCTAssertEqual(deck.keyboardFocusSerial(for: b), 0, "请求只发给命中的那一格")
        deck.focus(1)
        XCTAssertNil(deck.keyboardFocusRequest, "点按切窗格作废未消费的键盘请求，不弹软键盘")
        XCTAssertEqual(deck.keyboardFocusSerial(for: b), 0)
        XCTAssertEqual(deck.keyboardFocusSerial(for: a), 0)
    }

    func testKeyboardFocusRequestIsConsumedOnce() {
        var deck = DeckState()
        deck.open(term("a"))
        deck.openInNewPane(term("b"))
        deck.focusNext()
        let first = deck.keyboardFocusSerial(for: deck.panes[0].id)
        XCTAssertGreaterThan(first, 0)
        deck.focusNext()
        let second = deck.keyboardFocusSerial(for: deck.panes[1].id)
        XCTAssertGreaterThan(second, first, "序号单调递增，同一格的新请求也能区分")
        deck.consumeKeyboardFocus(serial: first)
        XCTAssertNotNil(deck.keyboardFocusRequest, "旧序号不能清掉新请求")
        deck.consumeKeyboardFocus(serial: second)
        XCTAssertNil(deck.keyboardFocusRequest)
        XCTAssertEqual(deck.keyboardFocusSerial(for: deck.panes[1].id), 0)
    }

    func testKeyboardFocusRequestNotPersisted() throws {
        var shell = IPadShellState()
        shell.deck.open(term("a"))
        shell.deck.openInNewPane(term("b"))
        shell.perform(.nextPane)
        XCTAssertNotNil(shell.deck.keyboardFocusRequest)
        XCTAssertFalse(shell.encoded.contains("keyboardFocus"), "一次性请求不进 SceneStorage")
        let restored = try XCTUnwrap(IPadShellState.decode(shell.encoded))
        XCTAssertNil(restored.deck.keyboardFocusRequest, "恢复窗口时不凭空抢键盘")
        XCTAssertEqual(restored.deck.panes, shell.deck.panes)
        XCTAssertEqual(restored.deck.focused, shell.deck.focused)
    }

    func testTerminalFocusGateIgnoresZeroAndRepeats() {
        XCTAssertFalse(TerminalFocusGate.shouldFocus(request: 0, last: 3), "回到 0（点按切走/切回）不是新请求")
        XCTAssertFalse(TerminalFocusGate.shouldFocus(request: 3, last: 3))
        XCTAssertTrue(TerminalFocusGate.shouldFocus(request: 4, last: 3))
        XCTAssertTrue(TerminalFocusGate.shouldFocus(request: 1, last: 0))
    }

    // MARK: - 窗格组

    func testOpenReplacesFocusedAndDedupes() {
        var deck = DeckState()
        deck.open(term("a"))
        deck.openInNewPane(term("b"))
        XCTAssertEqual(deck.panes.map(\.item?.targetId), ["a", "b"])
        XCTAssertEqual(deck.focused, 1)
        deck.open(term("a"))
        XCTAssertEqual(deck.focused, 0, "已开的目标只切焦点，不开第二份")
        XCTAssertEqual(deck.panes.count, 2)
        deck.open(term("c"))
        XCTAssertEqual(deck.panes.map(\.item?.targetId), ["c", "b"])
    }

    func testSameTargetIgnoresMissingComputer() {
        var deck = DeckState()
        deck.open(term("a", ""))
        deck.openInNewPane(term("a", "m"))
        XCTAssertEqual(deck.panes.count, 1, "调试路由没带电脑 id 也算同一个会话")
        XCTAssertEqual(deck.panes[0].item?.computerId, "m", "补上电脑 id")
        XCTAssertFalse(term("a", "m").sameTarget(as: term("a", "n")))
        XCTAssertFalse(term("a").sameTarget(as: DeckItem(kind: .chat, targetId: "a", title: "")))
    }

    func testNewPaneCapsAtFourAndFillsEmptySingle() {
        var deck = DeckState()
        deck.openInNewPane(term("a"))
        XCTAssertEqual(deck.panes.count, 1, "唯一的空格直接用")
        for id in ["b", "c", "d"] { deck.openInNewPane(term(id)) }
        XCTAssertEqual(deck.panes.count, 4)
        deck.openInNewPane(term("e"))
        XCTAssertEqual(deck.panes.count, 4, "满 4 格替换获焦格")
        XCTAssertEqual(deck.focusedItem?.targetId, "e")
        deck.addPane()
        XCTAssertEqual(deck.panes.count, 4)
    }

    func testFocusWrapsAndCloseKeepsFocusSensible() {
        var deck = DeckState()
        for id in ["a", "b", "c"] { deck.openInNewPane(term(id)) }
        XCTAssertEqual(deck.focused, 2)
        deck.focusNext()
        XCTAssertEqual(deck.focused, 0)
        deck.focusPrevious()
        XCTAssertEqual(deck.focused, 2)
        deck.close(at: 0)
        XCTAssertEqual(deck.focused, 1, "关掉前面的格，焦点跟着原格走")
        XCTAssertEqual(deck.focusedItem?.targetId, "c")
        deck.closeFocused()
        XCTAssertEqual(deck.panes.map(\.item?.targetId), ["b"])
        deck.closeFocused()
        XCTAssertEqual(deck.panes.count, 1)
        XCTAssertNil(deck.panes[0].item)
        deck.focus(9)
        XCTAssertEqual(deck.focused, 0, "越界忽略")
    }

    func testRemoveClearsDeletedTarget() {
        var deck = DeckState()
        deck.open(term("a"))
        deck.openInNewPane(DeckItem(kind: .chat, targetId: "x", title: "x", computerId: LocalChatListItem.computerId))
        deck.remove(DeckItem(kind: .chat, targetId: "x", title: ""))
        XCTAssertEqual(deck.panes.map(\.item?.targetId), ["a"])
    }

    // MARK: - 几何

    func testAutomaticShapes() {
        XCTAssertEqual(DeckShape.automatic(count: 1), .pane(0))
        XCTAssertEqual(DeckShape.automatic(count: 2).paneIndexes, [0, 1])
        XCTAssertEqual(DeckShape.automatic(count: 3).paneIndexes, [0, 1, 2])
        XCTAssertEqual(DeckShape.automatic(count: 4).paneIndexes, [0, 1, 2, 3])
        if case .split(let horizontal, _, _) = DeckShape.automatic(count: 2, stacked: true) {
            XCTAssertFalse(horizontal)
        } else { XCTFail() }
    }

    func testFramesTileWithSpacing() {
        let rect = CGRect(x: 0, y: 0, width: 1000, height: 800)
        let four = DeckShape.automatic(count: 4).frames(in: rect, spacing: 10)
        XCTAssertEqual(four.count, 4)
        XCTAssertEqual(four[0], CGRect(x: 0, y: 0, width: 495, height: 395))
        XCTAssertEqual(four[3], CGRect(x: 505, y: 405, width: 495, height: 395))
        // 桌面权重 40/30/30 左右三分
        let weighted = DeckShape.split(horizontal: true, children: [.pane(0), .pane(1), .pane(2)], weights: [40, 30, 30])
            .frames(in: CGRect(x: 0, y: 0, width: 1020, height: 100), spacing: 10)
        XCTAssertEqual(weighted[0]?.width ?? 0, 400, accuracy: 0.001)
        XCTAssertEqual(weighted[1]?.minX ?? 0, 410, accuracy: 0.001)
        XCTAssertEqual(weighted[2]?.maxX ?? 0, 1020, accuracy: 0.001)
        // 坏权重等分
        let bad = DeckShape.split(horizontal: false, children: [.pane(0), .pane(1)], weights: [0])
            .frames(in: CGRect(x: 0, y: 0, width: 100, height: 210), spacing: 10)
        XCTAssertEqual(bad[1]?.minY, 110)
    }

    // MARK: - 按区域自适应

    func testCompactAreaDetection() {
        XCTAssertFalse(DeckState.isCompact(CGSize(width: 1100, height: 900)), "横屏宽详情区")
        XCTAssertTrue(DeckState.isCompact(CGSize(width: 880, height: 600)), "宽 < 900")
        XCTAssertTrue(DeckState.isCompact(CGSize(width: 1000, height: 1300)), "竖向（iPad Pro 13 竖屏）")
    }

    func testCompactShapesByPaneCount() {
        let tall = CGSize(width: 1000, height: 1300)
        func deck(_ n: Int) -> DeckState {
            var d = DeckState()
            for i in 0..<n { d.openInNewPane(term("s\(i)")) }
            return d
        }
        XCTAssertEqual(deck(1).shape(for: tall), .pane(0))
        XCTAssertEqual(deck(2).shape(for: tall),
                       .split(horizontal: false, children: [.pane(0), .pane(1)], weights: [1, 1]), "2 格上下")
        XCTAssertEqual(deck(3).shape(for: tall),
                       .split(horizontal: false, children: [
                           .pane(0), .split(horizontal: true, children: [.pane(1), .pane(2)], weights: [1, 1]),
                       ], weights: [1, 1]), "3 格上 1 下 2")
        XCTAssertEqual(deck(4).shape(for: tall), .automatic(count: 4), "4 格田字")
        // 宽横向仍按原规则：2 格左右
        XCTAssertEqual(deck(2).shape(for: CGSize(width: 1200, height: 900)), .automatic(count: 2))
        // 窄格不会再被挤成一条：竖屏 4 格每格至少半宽
        let frames = deck(4).shape(for: tall).frames(in: CGRect(origin: .zero, size: tall), spacing: 8)
        XCTAssertTrue(frames.values.allSatisfy { $0.width >= 490 }, "\(frames)")
    }

    func testMirroredDesktopGeometryOnlyWhenWide() throws {
        var group = try XCTUnwrap(fixtureGroups().first { $0.layoutId == "L-infra" })
        group.computerId = "mac"
        var deck = DeckState()
        deck.mirror(group)
        let wide = CGSize(width: 1300, height: 900)
        guard case .split(true, let children, _) = deck.shape(for: wide) else { return XCTFail() }
        XCTAssertEqual(children.count, 4, "横向够宽：照搬桌面 4 列")
        XCTAssertEqual(deck.shape(for: CGSize(width: 1000, height: 1300)), .automatic(count: 4), "竖向：退化为田字")
        XCTAssertEqual(deck.shape(for: CGSize(width: 850, height: 700)), .automatic(count: 4), "窄：退化为田字")
        XCTAssertNotNil(deck.mirrorShape, "退化只影响显示，转回横屏仍照搬桌面比例")
    }

    // MARK: - 竖屏收栏 / 标题条

    func testPortraitMultiPaneCollapsesContentColumn() {
        XCTAssertEqual(IPadHomeView.columns(landscape: true, panes: 4), .all)
        XCTAssertEqual(IPadHomeView.columns(landscape: false, panes: 1), .doubleColumn)
        XCTAssertEqual(IPadHomeView.columns(landscape: false, panes: 2), .detailOnly)
    }

    func testNarrowPaneHeaderKeepsTitle() {
        XCTAssertTrue(PaneHeaderChrome.visible(width: 300) == (icon: true, index: true))
        let narrow = PaneHeaderChrome.visible(width: 160)
        XCTAssertFalse(narrow.index, "窄时先藏格号")
        XCTAssertTrue(narrow.icon)
        XCTAssertTrue(PaneHeaderChrome.visible(width: 120) == (icon: false, index: false))
        XCTAssertGreaterThanOrEqual(PaneHeaderChrome.minTitleWidth, 72, "约 6 个汉字")
    }

    // MARK: - 桌面布局镜像

    private func fixtureGroups() -> [MirrorGroup] {
        buildMirrorState(snapshot: MirrorFixture.snapshot(), running: MirrorFixture.sessions(),
                         localLaunches: [:], now: .now).groups
    }

    func testMirrorDesktopLayoutKeepsGeometry() throws {
        var group = try XCTUnwrap(fixtureGroups().first { $0.layoutId == "L-api" })
        group.computerId = "mac"
        var deck = DeckState()
        deck.mirror(group)
        XCTAssertEqual(deck.panes.map(\.item?.targetId), ["s-api", "s-shell", "s-web"])
        XCTAssertEqual(deck.panes.first?.item?.computerId, "mac")
        guard case .split(true, let children, let weights) = deck.shape else { return XCTFail("\(deck.shape)") }
        XCTAssertEqual(weights, [50, 50])
        XCTAssertEqual(children.last, .split(horizontal: false, children: [.pane(1), .pane(2)], weights: [55, 45]))
        // 增删窗格后回到自动排
        deck.addPane()
        XCTAssertEqual(deck.shape, .automatic(count: 4))
    }

    func testMirrorFourPaneLayoutAndFallbacks() throws {
        let groups = fixtureGroups()
        var deck = DeckState()
        deck.mirror(try XCTUnwrap(groups.first { $0.layoutId == "L-infra" }))
        XCTAssertEqual(deck.panes.count, 4)
        deck.mirror(try XCTUnwrap(groups.first { $0.layoutId == "L-notes" }))
        XCTAssertEqual(deck.panes.map(\.item?.targetId), ["s-notes"])
        XCTAssertEqual(deck.shape, .pane(0))
    }

    // MARK: - 多窗口共享连接

    @MainActor
    func testOnlyOneSceneDrivesPolling() async {
        let hub = ConnectionHub(vault: TokenVault(store: MemorySecretStore()), probe: { _ in false },
                                defaults: UserDefaults(suiteName: "hub-\(UUID().uuidString)")!,
                                contactsService: MockContactsService.shared)
        let a = UUID(), b = UUID()
        let first = Task { await hub.run(scene: a) }
        try? await Task.sleep(for: .milliseconds(50))
        let second = Task { await hub.run(scene: b) }
        try? await Task.sleep(for: .milliseconds(50))
        XCTAssertEqual(hub.pollingScene, a, "第二个窗口不另起轮询")
        hub.setVisible(.terminal, scene: a)
        hub.setVisible(.workspace, scene: b)
        XCTAssertEqual(hub.visibleTabs, [.terminal, .workspace])
        XCTAssertEqual(ConnectionHub.parts(for: hub.visibleTabs), [.mirror, .workspaces])
        first.cancel()
        await first.value
        XCTAssertNil(hub.pollingScene, "关掉的窗口交出轮询")
        XCTAssertEqual(hub.visibleTabs, [.workspace])
        second.cancel()
        await second.value
    }
}
