import XCTest

/// iPad 侧栏（活动栏 + 工作空间面板）截图：展开 / 收起 / 长按菜单 / 任务模式 / 亮暗。
/// 运行：`TEST_RUNNER_SHOT_DIR=<目录> TEST_RUNNER_SHOT_ADDRESS=<地址> xcodebuild test -scheme CCPanesUIShots
///   -only-testing:CCPanesUITests/IPadSidebarShotUITests …`（地址应答 /api/health、/api/auth/status；
///   可选 /api/session-index、/api/providers 给「最近」与 Provider 徽章供数）。
final class IPadSidebarShotUITests: XCTestCase {
    private var dir: String { ProcessInfo.processInfo.environment["SHOT_DIR"] ?? NSTemporaryDirectory() }
    private var address: String { ProcessInfo.processInfo.environment["SHOT_ADDRESS"] ?? "http://127.0.0.1:18081" }

    override func setUp() { continueAfterFailure = false }
    override func tearDown() { XCUIDevice.shared.orientation = .portrait }

    private func launch(_ extra: [String] = [], appearance: String = "dark", expanded: String = "w-main",
                        mode: String = "workspaces") -> XCUIApplication {
        let app = XCUIApplication()
        app.launchArguments = ["-directAddress", address, "-directOnly", "YES", "-acpMock", "YES",
                               "-mockMirror", "YES", "-appearance", appearance,
                               "-ipad.sidebar.expandedWorkspace", expanded, "-ipad.sidebar.mode", mode,
                               "-ipad.sidebar.collapsedGroups", "",
                               "-ipadTabs", "t:s-wait"] + extra
        app.launch()
        // 面板开合是持久化偏好（不能经启动参数钉死，否则点按收起写不进去）：收着就点开
        XCTAssertTrue(app.buttons["activity.folder"].waitForExistence(timeout: 15))
        if !app.buttons["搜索（⌘K）"].waitForExistence(timeout: 3) { app.buttons["activity.folder"].tap() }
        XCTAssertTrue(app.buttons["搜索（⌘K）"].waitForExistence(timeout: 5))
        sleep(4)
        return app
    }

    private func shot(_ name: String) throws {
        try XCUIScreen.main.screenshot().pngRepresentation
            .write(to: URL(fileURLWithPath: dir).appendingPathComponent("\(name).png"))
    }

    private func skipUnlessPad() throws {
        try XCTSkipUnless(UIDevice.current.userInterfaceIdiom == .pad, "仅 iPad")
    }

    func testExpandedDark() throws {
        try skipUnlessPad()
        XCUIDevice.shared.orientation = .landscapeLeft
        _ = launch()
        try shot("sidebar-expanded-dark")
    }

    func testExpandedLight() throws {
        try skipUnlessPad()
        XCUIDevice.shared.orientation = .landscapeLeft
        _ = launch(appearance: "light")
        try shot("sidebar-expanded-light")
    }

    func testTasksModeDark() throws {
        try skipUnlessPad()
        XCUIDevice.shared.orientation = .landscapeLeft
        _ = launch(mode: "tasks")
        try shot("sidebar-tasks-dark")
    }

    /// 点活动栏当前视图 = 收起面板（活动栏保留）。
    func testPanelCollapsed() throws {
        try skipUnlessPad()
        XCUIDevice.shared.orientation = .landscapeLeft
        let app = launch(expanded: "")
        app.buttons["activity.folder"].tap()
        XCTAssertTrue(waitGone(app.buttons["搜索（⌘K）"]))
        sleep(1)
        try shot("sidebar-panel-collapsed-dark")
        app.buttons["activity.folder"].tap()
        XCTAssertTrue(app.buttons["搜索（⌘K）"].waitForExistence(timeout: 5))
    }

    func testWorkspaceLongPressMenu() throws {
        try skipUnlessPad()
        XCUIDevice.shared.orientation = .landscapeLeft
        let app = launch(expanded: "")
        let row = app.buttons.matching(NSPredicate(format: "label BEGINSWITH %@", "cc-pane")).firstMatch
        XCTAssertTrue(row.waitForExistence(timeout: 5))
        row.press(forDuration: 1.0)
        XCTAssertTrue(app.buttons["新建 Agent 对话"].waitForExistence(timeout: 5))
        sleep(1)
        try shot("sidebar-workspace-menu-dark")
    }

    /// 行尾「⋯」点按 = 长按同一份菜单；「新建 Agent 对话」直接落在该工作空间（不再必选项目）。
    func testWorkspaceMoreButtonAndNewChat() throws {
        try skipUnlessPad()
        XCUIDevice.shared.orientation = .landscapeLeft
        let app = launch(expanded: "")
        let more = app.buttons.matching(NSPredicate(format: "label BEGINSWITH %@ AND label ENDSWITH %@",
                                                    "cc-pane", "的更多操作")).firstMatch
        XCTAssertTrue(more.waitForExistence(timeout: 5))
        try shot("sidebar-workspace-more-dark")
        more.tap()
        // 侧栏「最近」头也有同名按钮：只点菜单里的那一项
        let item = app.collectionViews.buttons["新建 Agent 对话"]
        XCTAssertTrue(item.waitForExistence(timeout: 5))
        sleep(1)
        try shot("sidebar-workspace-more-menu-dark")
        item.tap()
        XCTAssertTrue(app.navigationBars["新建对话"].waitForExistence(timeout: 5))
        sleep(2)
        try shot("new-chat-workspace-preset-dark")
    }

    func testSessionMoreButtonLight() throws {
        try skipUnlessPad()
        XCUIDevice.shared.orientation = .landscapeLeft
        let app = launch(appearance: "light", expanded: "w-infra")
        let more = app.buttons.matching(NSPredicate(format: "label == %@", "infra (Codex) 的更多操作")).firstMatch
        XCTAssertTrue(more.waitForExistence(timeout: 5))
        more.tap()
        XCTAssertTrue(app.buttons["在旁边的分屏打开"].waitForExistence(timeout: 5))
        sleep(1)
        try shot("sidebar-session-more-menu-light")
    }

    func testSessionLongPressMenuLight() throws {
        try skipUnlessPad()
        XCUIDevice.shared.orientation = .landscapeLeft
        let app = launch(appearance: "light", expanded: "w-infra")
        let card = app.buttons.matching(NSPredicate(format: "label CONTAINS %@", "infra (Codex)")).firstMatch
        XCTAssertTrue(card.waitForExistence(timeout: 5))
        card.press(forDuration: 1.0)
        XCTAssertTrue(app.buttons["在旁边的分屏打开"].waitForExistence(timeout: 5))
        sleep(1)
        try shot("sidebar-session-menu-light")
    }

    func testLayoutPanel() throws {
        try skipUnlessPad()
        XCUIDevice.shared.orientation = .landscapeLeft
        let app = launch()
        app.buttons.matching(NSPredicate(format: "label BEGINSWITH %@", "布局")).firstMatch.tap()
        sleep(2)
        try shot("sidebar-layouts-dark")
    }

    /// 活动栏「设备」= 侧栏面板切到设备视图（不弹 sheet）；点电脑在侧栏内 push 详情；再点「工作空间」切回。
    func testDevicesPanel() throws {
        try skipUnlessPad()
        XCUIDevice.shared.orientation = .landscapeLeft
        let app = launch()
        let devices = app.buttons["activity.macbook.and.iphone"]
        XCTAssertTrue(devices.waitForExistence(timeout: 5))
        devices.tap()
        XCTAssertTrue(app.buttons["配对新电脑"].waitForExistence(timeout: 5))
        XCTAssertFalse(app.buttons["搜索（⌘K）"].exists, "设备与工作空间同级切换，工作空间面板让位")
        XCTAssertFalse(app.buttons["完成"].exists, "侧栏面板不是 sheet")
        sleep(1)
        try shot("sidebar-devices-dark")
        let computer = app.switches.matching(NSPredicate(format: "label BEGINSWITH %@", "保持连接")).firstMatch
        XCTAssertTrue(computer.exists)
        app.staticTexts.matching(NSPredicate(format: "label BEGINSWITH %@", "127.0.0.1")).firstMatch.tap()
        XCTAssertTrue(app.buttons["删除这台电脑"].waitForExistence(timeout: 5) || app.textFields.firstMatch.exists,
                      "侧栏内 push 到电脑详情")
        sleep(1)
        try shot("sidebar-device-detail-dark")
        app.buttons["activity.folder"].tap()
        XCTAssertTrue(app.buttons["搜索（⌘K）"].waitForExistence(timeout: 5))
        sleep(1)
        try shot("sidebar-explorer-top-dark")
    }

    func testContactsPanel() throws {
        try skipUnlessPad()
        XCUIDevice.shared.orientation = .landscapeLeft
        let app = launch(["-mockContacts", "YES"])
        app.buttons["activity.person.crop.square"].tap()
        XCTAssertTrue(app.navigationBars["通讯录"].waitForExistence(timeout: 5))
        sleep(2)
        try shot("sidebar-contacts-dark")
    }

    private func waitGone(_ element: XCUIElement, timeout: TimeInterval = 5) -> Bool {
        let gone = expectation(for: NSPredicate(format: "exists == false"), evaluatedWith: element)
        return XCTWaiter.wait(for: [gone], timeout: timeout) == .completed
    }
}
