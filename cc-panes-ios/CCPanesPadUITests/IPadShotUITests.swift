import XCTest

/// iPad App 工作台截图 + 硬件键盘快捷键验证。
/// 运行：`TEST_RUNNER_SHOT_DIR=<目录> TEST_RUNNER_SHOT_ADDRESS=<地址> xcodebuild test -scheme CCPanesPadUIShots
///   -only-testing:CCPanesPadUITests/IPadShotUITests …`（地址只需应答 /api/health、/api/auth/status；数据全走 mock）
final class IPadShotUITests: XCTestCase {
    private var dir: String { ProcessInfo.processInfo.environment["SHOT_DIR"] ?? NSTemporaryDirectory() }
    private var address: String { ProcessInfo.processInfo.environment["SHOT_ADDRESS"] ?? "http://127.0.0.1:18081" }

    override func setUp() {
        continueAfterFailure = false
    }

    override func tearDown() {
        XCUIDevice.shared.orientation = .portrait
    }

    private func launch(_ extra: [String], appearance: String = "dark") -> XCUIApplication {
        let app = XCUIApplication()
        app.launchArguments = ["-directAddress", address, "-directOnly", "YES", "-acpMock", "YES",
                               "-mockMirror", "YES", "-mockContacts", "YES", "-localMock", "YES",
                               "-appearance", appearance, "-ipad.sidebar.panelOpen", "YES"] + extra
        app.launch()
        return app
    }

    private func shot(_ name: String) throws {
        try XCUIScreen.main.screenshot().pngRepresentation
            .write(to: URL(fileURLWithPath: dir).appendingPathComponent("\(name).png"))
    }

    private func cell(_ app: XCUIApplication, _ n: Int) -> XCUIElement {
        app.otherElements.matching(NSPredicate(format: "label BEGINSWITH %@", "分屏 \(n)")).firstMatch
    }

    private func tab(_ app: XCUIApplication, _ n: Int) -> XCUIElement {
        app.descendants(matching: .any).matching(NSPredicate(format: "label BEGINSWITH %@", "标签 \(n)：")).firstMatch
    }

    private func sidebarTitle(_ app: XCUIApplication) -> XCUIElement { app.buttons["搜索（⌘K）"] }

    // MARK: - 截图

    /// 横屏两分屏：终端会话（对话视图）+ Agent 对话，侧栏树展开。
    func testLandscapeTwoSplitDark() throws {
        XCUIDevice.shared.orientation = .landscapeLeft
        let app = launch(["-ipadTabs", "t:s-wait,c:mock-live,t:s-run", "-ipadSplit", "2"])
        XCTAssertTrue(cell(app, 2).waitForExistence(timeout: 15))
        sleep(4)
        try shot("ipad-landscape-split2-dark")
    }

    /// 横屏单屏终端：按键栏只在终端分屏底部、与分屏同宽。
    func testLandscapeSingleTerminalKeyBar() throws {
        XCUIDevice.shared.orientation = .landscapeLeft
        let app = launch(["-ipadTabs", "t:s-wait,t:s-run"])
        XCTAssertTrue(app.descendants(matching: .any)["terminal-key-bar"].waitForExistence(timeout: 15))
        sleep(3)
        try shot("ipad-landscape-single-terminal-dark")
    }

    /// 横屏单屏终端跟随电脑尺寸（60×40，比窗格瘦）：网格贴左上不居中，右上角给出「适配本机」，点了即铺满。
    func testLandscapeSingleTerminalFitLocal() throws {
        XCUIDevice.shared.orientation = .landscapeLeft
        let app = launch(["-ipadTabs", "t:s-run", "-mockTermCols", "60"])
        let fit = app.buttons["terminal.fitLocal"]
        XCTAssertTrue(fit.waitForExistence(timeout: 15), "放不满时出现「适配本机」")
        sleep(2)
        try shot("ipad-landscape-single-terminal-follow-dark")
        fit.tap()
        XCTAssertTrue(waitGone(fit), "开启适配本机后入口消失")
        sleep(2)
        try shot("ipad-landscape-single-terminal-fitlocal-dark")
    }

    /// 电脑面板：分组标题是「本机 iPad」（不被系统大写成 IPHONE）。
    func testComputersPanelDeviceName() throws {
        XCUIDevice.shared.orientation = .landscapeLeft
        let app = launch(["-initialTab", "computers"])
        XCTAssertTrue(app.staticTexts["本机 iPad"].waitForExistence(timeout: 15))
        sleep(1)
        try shot("ipad-computers-panel-dark")
    }

    /// 横屏两分屏都是终端：核对终端内边距与分屏间距。
    func testLandscapeTwoTerminalsDark() throws {
        XCUIDevice.shared.orientation = .landscapeLeft
        let app = launch(["-ipadTabs", "t:s-run,t:s-wait", "-ipadSplit", "2"])
        XCTAssertTrue(cell(app, 2).waitForExistence(timeout: 15))
        sleep(4)
        try shot("ipad-landscape-split2-terminals-dark")
    }

    /// 横屏单屏 Agent 对话：消息列与输入框同一条左右边距线。
    func testLandscapeSingleChatDark() throws {
        XCUIDevice.shared.orientation = .landscapeLeft
        let app = launch(["-ipadTabs", "c:mock-live"])
        XCTAssertTrue(tab(app, 1).waitForExistence(timeout: 15))
        sleep(4)
        try shot("ipad-landscape-single-chat-dark")
    }

    /// 横屏四分屏（按桌面布局 infra · k8s），浅色，聚焦第 2 格（按键栏只在它下面）。
    func testLandscapeFourSplitLight() throws {
        XCUIDevice.shared.orientation = .landscapeLeft
        let app = launch(["-ipadMirror", "L-infra", "-ipadFocus", "2"], appearance: "light")
        XCTAssertTrue(cell(app, 4).waitForExistence(timeout: 15))
        sleep(4)
        try shot("ipad-landscape-split4-light")
    }

    /// 竖屏两分屏（上下排）+ 侧栏收起。
    func testPortraitTwoSplitSidebarHidden() throws {
        XCUIDevice.shared.orientation = .portrait
        let app = launch(["-ipadTabs", "t:s-wait,c:mock-live", "-ipadSplit", "2", "-ipadSidebar", "hidden"])
        XCTAssertTrue(cell(app, 2).waitForExistence(timeout: 15))
        sleep(4)
        try shot("ipad-portrait-split2-sidebar-hidden-dark")
    }

    /// 竖屏单屏 + 侧栏，浅色。
    func testPortraitSingleLight() throws {
        XCUIDevice.shared.orientation = .portrait
        let app = launch(["-ipadTabs", "c:mock-live,t:s-run"], appearance: "light")
        XCTAssertTrue(sidebarTitle(app).waitForExistence(timeout: 15))
        sleep(4)
        try shot("ipad-portrait-single-light")
    }

    /// ⌘K 命令面板（搜索「cc」）。
    func testCommandPalette() throws {
        XCUIDevice.shared.orientation = .landscapeLeft
        let app = launch(["-ipadTabs", "t:s-wait,c:mock-live"])
        XCTAssertTrue(tab(app, 2).waitForExistence(timeout: 15))
        sleep(2)
        app.typeKey("k", modifierFlags: .command)
        let field = app.textFields["palette-field"]
        // 冷启动后的第一次按键偶尔在场景成为 key window 之前送达：没出来就再按一次
        if !field.waitForExistence(timeout: 3) { app.typeKey("k", modifierFlags: .command) }
        XCTAssertTrue(field.waitForExistence(timeout: 5), "⌘K 打开命令面板")
        field.typeText("cc")
        sleep(2)
        try shot("ipad-landscape-palette-dark")
    }

    // MARK: - 键盘

    /// ⌘] / ⌘[ 切分屏、⌘1 切标签、⌘W 关标签、⌘\ 收起 / 展开侧栏、⌘T 新建（打开新建面板）。
    func testKeyboardShortcuts() throws {
        XCUIDevice.shared.orientation = .landscapeLeft
        let app = launch(["-ipadTabs", "t:s-wait,t:s-run,t:s-idle", "-ipadSplit", "2", "-ipadFocus", "1"])
        XCTAssertTrue(cell(app, 2).waitForExistence(timeout: 15))
        XCTAssertTrue(waitLabel(cell(app, 1), contains: "当前"), cell(app, 1).label)

        app.typeKey("]", modifierFlags: .command)
        XCTAssertTrue(waitLabel(cell(app, 2), contains: "当前"), "⌘] 下一个分屏")
        app.typeKey("[", modifierFlags: .command)
        XCTAssertTrue(waitLabel(cell(app, 1), contains: "当前"), "⌘[ 上一个分屏")

        app.typeKey("3", modifierFlags: .command)
        XCTAssertTrue(waitLabel(tab(app, 3), contains: "当前"), "⌘3 切到第 3 个标签")
        app.typeKey("w", modifierFlags: .command)
        XCTAssertTrue(waitGone(tab(app, 3)), "⌘W 关闭当前标签")

        app.typeKey("\\", modifierFlags: .command)
        XCTAssertTrue(waitGone(sidebarTitle(app)), "⌘\\ 收起侧栏")
        app.typeKey("\\", modifierFlags: .command)
        XCTAssertTrue(sidebarTitle(app).waitForExistence(timeout: 5), "⌘\\ 展开侧栏")

        app.typeKey("t", modifierFlags: .command)
        XCTAssertTrue(app.textFields["palette-new-field"].waitForExistence(timeout: 5), "⌘T 新建")
        try shot("ipad-keyboard-new-session")
    }

    private func waitLabel(_ element: XCUIElement, contains text: String) -> Bool {
        let predicate = NSPredicate(format: "label CONTAINS %@", text)
        return XCTWaiter.wait(for: [expectation(for: predicate, evaluatedWith: element)], timeout: 5) == .completed
    }

    private func waitGone(_ element: XCUIElement) -> Bool {
        let predicate = NSPredicate(format: "exists == false")
        return XCTWaiter.wait(for: [expectation(for: predicate, evaluatedWith: element)], timeout: 5) == .completed
    }
}
