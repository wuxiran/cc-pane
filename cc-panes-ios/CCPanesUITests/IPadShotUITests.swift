import XCTest

/// iPad 截图 + 硬件键盘快捷键验证（只在 iPad 模拟器上有意义；iPhone 上自动跳过）。
/// 运行：`SHOT_DIR=<目录> xcodebuild test -scheme CCPanesUIShots -only-testing:CCPanesUITests/IPadShotUITests …`
final class IPadShotUITests: XCTestCase {
    private var dir: String { ProcessInfo.processInfo.environment["SHOT_DIR"] ?? NSTemporaryDirectory() }
    private var address: String { ProcessInfo.processInfo.environment["SHOT_ADDRESS"] ?? "http://127.0.0.1:18081" }

    private func launch(_ extra: [String]) -> XCUIApplication {
        let app = XCUIApplication()
        app.launchArguments = ["-directAddress", address, "-directOnly", "YES", "-acpMock", "YES",
                               "-mockMirror", "YES", "-mockContacts", "YES", "-localMock", "YES",
                               "-appearance", "dark"] + extra
        app.launch()
        return app
    }

    private func shot(_ name: String) throws {
        try XCUIScreen.main.screenshot().pngRepresentation
            .write(to: URL(fileURLWithPath: dir).appendingPathComponent("\(name).png"))
    }

    private func skipUnlessPad() throws {
        try XCTSkipUnless(UIDevice.current.userInterfaceIdiom == .pad, "仅 iPad")
    }

    private func pane(_ app: XCUIApplication, _ n: Int) -> XCUIElement {
        app.otherElements.matching(NSPredicate(format: "label BEGINSWITH %@", "窗格 \(n)")).firstMatch
    }

    /// 横屏：终端布局按桌面 cc-pane 分屏（三格）。
    func testLandscapeMirroredLayout() throws {
        try skipUnlessPad()
        XCUIDevice.shared.orientation = .landscapeLeft
        let app = launch(["-initialTab", "terminal", "-ipadMirror", "L-main"])
        XCTAssertTrue(pane(app, 3).waitForExistence(timeout: 15))
        sleep(3)
        try shot("ipad-landscape-mirror")
    }

    /// 横屏：「终端 + 对话」左右并排（对话为 mock）。
    func testLandscapeTerminalAndChat() throws {
        try skipUnlessPad()
        XCUIDevice.shared.orientation = .landscapeLeft
        let app = launch(["-initialTab", "chat", "-ipadDeck", "t:s-run,c:mock-live"])
        XCTAssertTrue(pane(app, 2).waitForExistence(timeout: 15))
        sleep(4)
        try shot("ipad-landscape-terminal-chat")
    }

    /// 竖屏：4 格田字，中栏自动收起。
    func testPortraitFourPanes() throws {
        try skipUnlessPad()
        XCUIDevice.shared.orientation = .portrait
        let app = launch(["-initialTab", "terminal", "-ipadMirror", "L-infra"])
        XCTAssertTrue(pane(app, 4).waitForExistence(timeout: 15))
        sleep(3)
        try shot("ipad-portrait-four")
    }

    /// 竖屏：3 格（上 1 下 2），中栏自动收起。
    func testPortraitThreePanes() throws {
        try skipUnlessPad()
        XCUIDevice.shared.orientation = .portrait
        let app = launch(["-initialTab", "terminal", "-ipadMirror", "L-main"])
        XCTAssertTrue(pane(app, 3).waitForExistence(timeout: 15))
        sleep(3)
        try shot("ipad-portrait-three")
    }

    /// 硬件键盘：⌘2 切通讯录、⌘K 搜索、⌘] / ⌘[ 切窗格、⌘W 关窗格、⌘D 新增窗格。
    func testKeyboardShortcuts() throws {
        try skipUnlessPad()
        XCUIDevice.shared.orientation = .landscapeLeft
        let app = launch(["-initialTab", "terminal", "-ipadDeck", "t:s-wait,t:s-run", "-ipadFocus", "1"])
        XCTAssertTrue(pane(app, 2).waitForExistence(timeout: 15))
        XCTAssertTrue(pane(app, 1).label.contains("当前"), pane(app, 1).label)

        app.typeKey("]", modifierFlags: .command)
        XCTAssertTrue(waitLabel(pane(app, 2), contains: "当前"), pane(app, 2).label)
        app.typeKey("[", modifierFlags: .command)
        XCTAssertTrue(waitLabel(pane(app, 1), contains: "当前"), pane(app, 1).label)

        app.typeKey("d", modifierFlags: .command)
        XCTAssertTrue(pane(app, 3).waitForExistence(timeout: 5), "⌘D 新增窗格")
        app.typeKey("w", modifierFlags: .command)
        XCTAssertTrue(waitGone(pane(app, 3)), "⌘W 关掉获焦的第 3 格")

        app.typeKey("2", modifierFlags: .command)
        XCTAssertTrue(app.navigationBars["通讯录"].waitForExistence(timeout: 5), "⌘2 → 通讯录")
        app.typeKey("k", modifierFlags: .command)
        XCTAssertTrue(app.navigationBars["搜索"].waitForExistence(timeout: 5), "⌘K → 搜索")
        try shot("ipad-keyboard-search")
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
