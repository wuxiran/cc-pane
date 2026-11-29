import XCTest

/// 终端会话「对话视图」截图（`-mockMirror` 样例数据，无需电脑）。
/// 运行：`SHOT_DIR=<目录> xcodebuild test -scheme CCPanesUIShots -only-testing:CCPanesUITests/ConversationShotUITests …`
final class ConversationShotUITests: XCTestCase {
    private var dir: String { ProcessInfo.processInfo.environment["SHOT_DIR"] ?? NSTemporaryDirectory() }
    private var address: String { ProcessInfo.processInfo.environment["SHOT_ADDRESS"] ?? "http://127.0.0.1:18081" }

    private func launch(_ extra: [String]) -> XCUIApplication {
        let app = XCUIApplication()
        app.launchArguments = ["-directAddress", address, "-directOnly", "YES", "-mockMirror", "YES",
                               "-appearance", "dark"] + extra
        app.launch()
        return app
    }

    private func shot(_ name: String) throws {
        try XCUIScreen.main.screenshot().pngRepresentation
            .write(to: URL(fileURLWithPath: dir).appendingPathComponent("\(name).png"))
    }

    /// iPhone / iPad 单会话：等待确认卡 + 选项按钮；再切到「终端」兜底视图。
    func testWaitingConversationAndTerminalSwitch() throws {
        let app = launch(["-openSession", "s-wait"])
        XCTAssertTrue(app.staticTexts["等待你确认"].waitForExistence(timeout: 20))
        sleep(1)
        try shot("conversation-waiting")
        app.segmentedControls.buttons["终端"].tap()
        sleep(2)
        try shot("conversation-switched-terminal")
    }

    /// iPad 横屏两格：两个 Claude 会话都以对话视图显示。
    func testIPadDeckConversations() throws {
        try XCTSkipUnless(UIDevice.current.userInterfaceIdiom == .pad, "仅 iPad")
        XCUIDevice.shared.orientation = .landscapeLeft
        let app = launch(["-ipadTabs", "t:s-wait,t:s-run", "-ipadSplit", "2"])
        XCTAssertTrue(app.staticTexts["等待你确认"].waitForExistence(timeout: 20))
        sleep(2)
        try shot("conversation-ipad-deck")
    }

    /// iPad 横屏单格：对话铺满整格（正文限宽居中，不留大块空白）。
    func testIPadSingleConversation() throws {
        try XCTSkipUnless(UIDevice.current.userInterfaceIdiom == .pad, "仅 iPad")
        XCUIDevice.shared.orientation = .landscapeLeft
        let app = launch(["-ipadTabs", "t:s-run,t:s-wait", "-ipadSplit", "1", "-acpMock", "YES"])
        XCTAssertTrue(app.staticTexts["等待你确认"].waitForExistence(timeout: 20))
        sleep(2)
        try shot("conversation-ipad-single")
    }

    /// iPad 横屏单格 Agent 对话（ACP mock）。
    func testIPadSingleAgentChat() throws {
        try XCTSkipUnless(UIDevice.current.userInterfaceIdiom == .pad, "仅 iPad")
        XCUIDevice.shared.orientation = .landscapeLeft
        let app = launch(["-ipadTabs", "t:s-run,c:mock-live", "-ipadSplit", "1", "-acpMock", "YES"])
        sleep(6)
        try shot("chat-ipad-single")
    }

    /// iPad 横屏四格：对话 + Agent 对话混排。
    func testIPadFourSplitConversations() throws {
        try XCTSkipUnless(UIDevice.current.userInterfaceIdiom == .pad, "仅 iPad")
        XCUIDevice.shared.orientation = .landscapeLeft
        let app = launch(["-ipadTabs", "t:s-wait,c:mock-live,t:s-run,t:s-idle", "-ipadSplit", "4", "-acpMock", "YES"])
        XCTAssertTrue(app.staticTexts["等待你确认"].waitForExistence(timeout: 20))
        sleep(3)
        try shot("conversation-ipad-split4")
    }
}
