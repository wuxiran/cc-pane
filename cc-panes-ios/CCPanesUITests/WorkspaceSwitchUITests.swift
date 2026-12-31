import XCTest

/// 工作空间切换的端到端验证（演示数据）：首页按工作空间收窄并记住；工作空间详情里原地换到另一个。
final class WorkspaceSwitchUITests: XCTestCase {
    override func setUp() { continueAfterFailure = false }

    private func launch(_ args: [String] = []) -> XCUIApplication {
        let app = XCUIApplication()
        app.launchArguments = ["-demoMode", "YES"] + args
        app.launch()
        return app
    }

    /// 菜单项的名字后面可能跟着活会话汇总（「基础设施, 1 在跑」）。
    private func menuItem(_ app: XCUIApplication, _ name: String) -> XCUIElement {
        app.buttons.matching(NSPredicate(format: "label BEGINSWITH %@", name)).firstMatch
    }

    private func shot(_ name: String) {
        let attachment = XCTAttachment(screenshot: XCUIScreen.main.screenshot())
        attachment.name = name
        attachment.lifetime = .keepAlways
        add(attachment)
    }

    @MainActor
    func testHomeFilterNarrowsToAWorkspaceAndIsRemembered() throws {
        var app = launch()
        var filter = app.buttons["home-filter"].firstMatch
        XCTAssertTrue(filter.waitForExistence(timeout: 30))
        filter.tap()
        let infra = menuItem(app, "基础设施")
        XCTAssertTrue(infra.waitForExistence(timeout: 5))
        shot("home-filter-menu")
        infra.tap()
        XCTAssertTrue(app.navigationBars["基础设施"].waitForExistence(timeout: 5))
        XCTAssertTrue(app.staticTexts["整理 v2 API 迁移指南"].waitForExistence(timeout: 5))
        XCTAssertFalse(app.staticTexts["429 时显示重试倒计时"].exists, "别的工作空间的会话不该出现")
        shot("home-scoped")
        app.terminate()

        app = launch()
        XCTAssertTrue(app.navigationBars["基础设施"].waitForExistence(timeout: 30), "重开 App 还是上次的工作空间")
        filter = app.buttons["home-filter"].firstMatch
        filter.tap()
        app.buttons["全部工作空间"].firstMatch.tap()
        XCTAssertTrue(app.navigationBars["会话"].waitForExistence(timeout: 5))
        XCTAssertTrue(app.staticTexts["429 时显示重试倒计时"].waitForExistence(timeout: 5))
    }

    @MainActor
    func testHomeChipsSwitchWorkspaceWithOneTap() throws {
        let app = launch()
        let bar = app.scrollViews["workspace-chips"].firstMatch
        XCTAssertTrue(bar.waitForExistence(timeout: 30))
        shot("home-chips")
        bar.buttons["基础设施"].tap()
        XCTAssertTrue(app.navigationBars["基础设施"].waitForExistence(timeout: 5))
        XCTAssertFalse(app.staticTexts["429 时显示重试倒计时"].exists)
        shot("home-chip-selected")
        bar.buttons["基础设施"].tap()
        XCTAssertTrue(app.navigationBars["会话"].waitForExistence(timeout: 5), "再点一下当前的回到全部")
        bar.buttons["产品主线"].tap()
        XCTAssertTrue(app.navigationBars["产品主线"].waitForExistence(timeout: 5))
        bar.buttons["全部"].tap()
        XCTAssertTrue(app.navigationBars["会话"].waitForExistence(timeout: 5))
    }

    @MainActor
    func testWorkspaceDetailSwitchesInPlace() throws {
        // 不用 -workspaceOpen：那个调试参数在列表为空时会再把工作空间推回去，测不了返回
        let app = launch(["-initialTab", "workspace"])
        let row = app.buttons.matching(NSPredicate(format: "label BEGINSWITH %@", "产品主线")).firstMatch
        XCTAssertTrue(app.navigationBars["工作空间"].waitForExistence(timeout: 30))
        for _ in 0..<4 where !row.waitForExistence(timeout: 3) { app.swipeUp() }
        XCTAssertTrue(row.isHittable)
        row.tap()
        let button = app.buttons["workspace-switch"].firstMatch
        XCTAssertTrue(button.waitForExistence(timeout: 30))
        button.tap()
        let infra = menuItem(app, "基础设施")
        XCTAssertTrue(infra.waitForExistence(timeout: 5))
        shot("workspace-switch-menu")
        infra.tap()
        XCTAssertTrue(app.navigationBars["基础设施"].waitForExistence(timeout: 5))
        shot("workspace-switched")
        app.navigationBars["基础设施"].buttons["BackButton"].tap()
        XCTAssertTrue(app.navigationBars["工作空间"].waitForExistence(timeout: 5), "返回一步回到列表")
    }
}
