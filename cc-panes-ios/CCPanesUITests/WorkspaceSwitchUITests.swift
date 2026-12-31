import XCTest

/// 工作空间切换的端到端验证（演示数据）：侧边栏里选工作空间，首页只看它并记住；从全部工作空间里挑一个也一样。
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

    private func openDrawer(_ app: XCUIApplication) {
        let menu = app.buttons["open-drawer"].firstMatch
        XCTAssertTrue(menu.waitForExistence(timeout: 30))
        menu.tap()
        XCTAssertTrue(app.buttons["drawer-all"].firstMatch.waitForExistence(timeout: 5))
    }

    @MainActor
    func testDrawerNarrowsHomeToAWorkspaceAndIsRemembered() throws {
        var app = launch()
        openDrawer(app)
        shot("drawer")
        menuItem(app, "基础设施").tap()
        XCTAssertTrue(app.navigationBars["基础设施"].waitForExistence(timeout: 5))
        XCTAssertFalse(app.buttons["drawer-all"].firstMatch.exists, "选完侧边栏要收起")
        XCTAssertTrue(app.staticTexts["整理 v2 API 迁移指南"].waitForExistence(timeout: 5))
        XCTAssertFalse(app.staticTexts["429 时显示重试倒计时"].exists, "别的工作空间的会话不该出现")
        XCTAssertTrue(app.staticTexts["docs-site"].waitForExistence(timeout: 5), "选中工作空间后底下有它的项目")
        shot("home-scoped")
        app.terminate()

        app = launch()
        XCTAssertTrue(app.navigationBars["基础设施"].waitForExistence(timeout: 30), "重开 App 还是上次的工作空间")
        openDrawer(app)
        app.buttons["drawer-all"].firstMatch.tap()
        XCTAssertTrue(app.navigationBars["全部会话"].waitForExistence(timeout: 5))
        XCTAssertTrue(app.staticTexts["429 时显示重试倒计时"].waitForExistence(timeout: 5))
    }

    @MainActor
    func testDrawerReachesWorkspacesSearchAndBack() throws {
        let app = launch()
        openDrawer(app)
        app.buttons["drawer-manage-workspaces"].firstMatch.tap()
        XCTAssertTrue(app.navigationBars["工作空间"].waitForExistence(timeout: 5))
        openDrawer(app)
        app.buttons["drawer-search"].firstMatch.tap()
        XCTAssertTrue(app.navigationBars["搜索"].waitForExistence(timeout: 5))
        app.buttons["完成"].firstMatch.tap()
        openDrawer(app)
        app.buttons["drawer-all"].firstMatch.tap()
        XCTAssertTrue(app.navigationBars["全部会话"].waitForExistence(timeout: 5))
        // 点暗处关掉
        openDrawer(app)
        app.buttons["drawer-dim"].firstMatch.tap()
        XCTAssertFalse(app.buttons["drawer-all"].firstMatch.waitForExistence(timeout: 2))
    }

    @MainActor
    func testPickingFromAllWorkspacesNarrowsHome() throws {
        let app = launch(["-initialTab", "workspace"])
        let row = app.buttons.matching(NSPredicate(format: "label BEGINSWITH %@", "基础设施")).firstMatch
        XCTAssertTrue(app.navigationBars["工作空间"].waitForExistence(timeout: 30))
        for _ in 0..<4 where !row.waitForExistence(timeout: 3) { app.swipeUp() }
        XCTAssertTrue(row.isHittable)
        row.tap()
        XCTAssertTrue(app.navigationBars["基础设施"].waitForExistence(timeout: 5), "点一个工作空间回到会话首页只看它")
        XCTAssertTrue(app.buttons["new-session"].firstMatch.waitForExistence(timeout: 5))
        // 收尾：恢复成看全部，免得影响后面的测试
        openDrawer(app)
        app.buttons["drawer-all"].firstMatch.tap()
        XCTAssertTrue(app.navigationBars["全部会话"].waitForExistence(timeout: 5))
    }
}
