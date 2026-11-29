import XCTest

/// iPad App：终端会话「对话视图」在工作台分屏里的截图（`-mockMirror` 样例数据，无需电脑）。
/// 运行：`SHOT_DIR=<目录> xcodebuild test -scheme CCPanesPadUIShots -only-testing:CCPanesPadUITests/PadConversationShotUITests …`
final class PadConversationShotUITests: XCTestCase {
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

    /// iPad 横屏两格：两个 Claude 会话都以对话视图显示。
    func testIPadDeckConversations() throws {
        XCUIDevice.shared.orientation = .landscapeLeft
        let app = launch(["-ipadTabs", "t:s-wait,t:s-run", "-ipadSplit", "2"])
        XCTAssertTrue(app.staticTexts["等待你确认"].waitForExistence(timeout: 20))
        sleep(2)
        try shot("conversation-ipad-deck")
    }
}
