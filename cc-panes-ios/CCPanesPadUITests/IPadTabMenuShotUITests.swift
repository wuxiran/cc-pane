import XCTest

/// iPad 工作台：侧栏新宽度 + 标签菜单（长按 / 「⋯」）+ 内联重命名 截图与交互验证。
/// 运行：`TEST_RUNNER_SHOT_DIR=<目录> TEST_RUNNER_SHOT_ADDRESS=<地址> xcodebuild test -scheme CCPanesPadUIShots
///   -only-testing:CCPanesPadUITests/IPadTabMenuShotUITests …`（地址应答 /api/health、/api/auth/status）
final class IPadTabMenuShotUITests: XCTestCase {
    private var dir: String { ProcessInfo.processInfo.environment["SHOT_DIR"] ?? NSTemporaryDirectory() }
    private var address: String { ProcessInfo.processInfo.environment["SHOT_ADDRESS"] ?? "http://127.0.0.1:18081" }

    override func setUp() { continueAfterFailure = false }
    override func tearDown() { XCUIDevice.shared.orientation = .portrait }

    private func launch() -> XCUIApplication {
        let app = XCUIApplication()
        app.launchArguments = ["-directAddress", address, "-directOnly", "YES", "-acpMock", "YES",
                               "-mockMirror", "YES", "-mockContacts", "YES", "-appearance", "dark",
                               "-ipad.sidebar.expandedWorkspace", "w-main", "-ipad.sidebar.mode", "workspaces",
                               "-ipadTabs", "t:s-wait,c:mock-live,t:s-run"]
        app.launch()
        XCTAssertTrue(app.buttons["activity.folder"].waitForExistence(timeout: 15))
        if !app.buttons["搜索（⌘K）"].waitForExistence(timeout: 3) { app.buttons["activity.folder"].tap() }
        XCTAssertTrue(app.buttons["搜索（⌘K）"].waitForExistence(timeout: 5))
        sleep(3)
        return app
    }

    private func shot(_ name: String) throws {
        try XCUIScreen.main.screenshot().pngRepresentation
            .write(to: URL(fileURLWithPath: dir).appendingPathComponent("\(name).png"))
    }

    private func tab(_ app: XCUIApplication, _ n: Int) -> XCUIElement {
        app.descendants(matching: .any).matching(NSPredicate(format: "label BEGINSWITH %@", "标签 \(n)：")).firstMatch
    }

    func testSidebarWidthTabMenuAndRename() throws {
        try XCTSkipUnless(UIDevice.current.userInterfaceIdiom == .pad, "仅 iPad")
        XCUIDevice.shared.orientation = .landscapeLeft
        let app = launch()
        XCTAssertTrue(app.descendants(matching: .any)["sidebar-resize-handle"].exists, "侧栏与主区之间有拖拽把手")
        try shot("pad-sidebar-width")

        // 长按标签 → 菜单（重命名在首位，顺序对照桌面）
        let first = tab(app, 1)
        XCTAssertTrue(first.waitForExistence(timeout: 5))
        first.press(forDuration: 1.0)
        let rename = app.buttons["重命名"]
        XCTAssertTrue(rename.waitForExistence(timeout: 5))
        XCTAssertTrue(app.buttons["关闭标签"].exists)
        sleep(1)
        try shot("pad-tab-menu-longpress")
        rename.tap()

        let field = app.textFields["重命名标签"]
        XCTAssertTrue(field.waitForExistence(timeout: 5))
        sleep(1)
        if let value = field.value as? String, !value.isEmpty {
            field.typeText(String(repeating: XCUIKeyboardKey.delete.rawValue, count: value.count))
        }
        field.typeText("构建机")
        try shot("pad-tab-renaming")
        field.typeText("\n")
        XCTAssertTrue(app.descendants(matching: .any)
            .matching(NSPredicate(format: "label BEGINSWITH %@", "标签 1：构建机")).firstMatch
            .waitForExistence(timeout: 5), "重命名生效")

        // 当前标签上的「⋯」菜单
        first.tap()
        let more = app.buttons["构建机 的更多操作"]
        XCTAssertTrue(more.waitForExistence(timeout: 5))
        more.tap()
        XCTAssertTrue(app.buttons["恢复默认标题"].waitForExistence(timeout: 5))
        sleep(1)
        try shot("pad-tab-menu-ellipsis")
    }
}
