import XCTest

/// iPad 工作台顶部布局条：截图 + ⌘⌥n 切布局 + ⌘⌥L 收起 / 展开。
/// 运行同 `IPadShotUITests`（`TEST_RUNNER_SHOT_DIR` / `TEST_RUNNER_SHOT_ADDRESS`，数据全走 mock）。
final class IPadLayoutBarShotUITests: XCTestCase {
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

    private func card(_ app: XCUIApplication, _ id: String) -> XCUIElement {
        app.descendants(matching: .any)["layout-card." + id]
    }

    private func waitSelected(_ element: XCUIElement, _ selected: Bool = true) -> Bool {
        let predicate = NSPredicate(format: "isSelected == %@", NSNumber(value: selected))
        return XCTWaiter().wait(for: [expectation(for: predicate, evaluatedWith: element)], timeout: 10) == .completed
    }

    /// 横屏舒适档：多布局（cc-pane / infra 两组 + 散布局 + 空布局），按 infra · k8s 分屏、该卡高亮；
    /// 再 ⌘⌥2 切到条上第 2 个布局（agent 协作）。
    func testLandscapeComfortableAndShortcut() throws {
        XCUIDevice.shared.orientation = .landscapeLeft
        let app = launch(["-ipad.layoutBar.mode", "topbar", "-ipad.layoutBar.density", "comfortable",
                          "-ipad.layoutBar.collapsedGroups", "", "-ipadMirror", "L-infra"])
        let infra = card(app, "L-infra")
        XCTAssertTrue(infra.waitForExistence(timeout: 15))
        XCTAssertTrue(waitSelected(infra))
        sleep(3)
        try shot("layoutbar-landscape-comfortable-dark")

        app.typeKey("2", modifierFlags: [.command, .option])
        XCTAssertTrue(waitSelected(card(app, "L-agent")))
        XCTAssertTrue(waitSelected(infra, false))
        sleep(2)
        try shot("layoutbar-landscape-cmd-opt-2-dark")

        // 点卡片 = 按该布局分屏
        card(app, "L-review").tap()
        XCTAssertTrue(waitSelected(card(app, "L-review")))
    }

    /// 横屏浅色紧凑档，infra 组折叠（正在显示的 api-server 仍紧跟组头）。
    func testLandscapeCompactCollapsedGroupLight() throws {
        XCUIDevice.shared.orientation = .landscapeLeft
        let app = launch(["-ipad.layoutBar.mode", "topbar", "-ipad.layoutBar.density", "compact",
                          "-ipad.layoutBar.collapsedGroups", "infra", "-ipadMirror", "L-api"], appearance: "light")
        let api = card(app, "L-api")
        XCTAssertTrue(api.waitForExistence(timeout: 15))
        XCTAssertTrue(waitSelected(api))
        XCTAssertFalse(card(app, "L-infra").exists, "折叠组里没在显示的布局不上条")
        sleep(3)
        try shot("layoutbar-landscape-compact-collapsed-group-light")
    }

    /// ⌘⌥L 收起布局条：条消失、活动栏出现「布局」图标；再按恢复。
    func testCollapseToActivityBar() throws {
        XCUIDevice.shared.orientation = .landscapeLeft
        let app = launch(["-ipadMirror", "L-main"])
        let bar = app.descendants(matching: .any)["layout-top-bar"]
        XCTAssertTrue(card(app, "L-main").waitForExistence(timeout: 15))
        app.typeKey("l", modifierFlags: [.command, .option])
        XCTAssertTrue(XCTWaiter().wait(for: [expectation(for: NSPredicate(format: "exists == false"), evaluatedWith: bar)],
                                       timeout: 5) == .completed)
        let layoutsIcon = app.buttons.matching(NSPredicate(format: "label BEGINSWITH %@", "布局，共")).firstMatch
        XCTAssertTrue(layoutsIcon.waitForExistence(timeout: 5))
        sleep(2)
        try shot("layoutbar-collapsed-dark")
        app.typeKey("l", modifierFlags: [.command, .option])
        XCTAssertTrue(card(app, "L-main").waitForExistence(timeout: 5))
        XCTAssertFalse(layoutsIcon.exists, "布局条在顶部时活动栏不放布局入口（同桌面）")
    }
}
