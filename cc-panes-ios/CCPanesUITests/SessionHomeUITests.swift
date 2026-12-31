import XCTest

/// 首页「会话」（演示模式）：leader 固定可见、展开 worker、从 worker 一键回 leader。
@MainActor
final class SessionHomeUITests: XCTestCase {
    func testLeaderToWorkerAndBack() throws {
        continueAfterFailure = false
        let app = XCUIApplication()
        app.launchArguments = ["-demoMode", "YES", "-appearance", "light"]
        app.launch()
        let expand = app.buttons["展开 worker"].firstMatch
        XCTAssertTrue(expand.waitForExistence(timeout: 20), "首页没有团队")
        expand.tap()
        let worker = app.buttons.matching(NSPredicate(format: "label BEGINSWITH 'worker，'")).firstMatch
        XCTAssertTrue(worker.waitForExistence(timeout: 5), "展开后没有 worker")
        attach(app, "team-expanded")
        worker.tap()
        let crown = app.buttons["open-leader"].firstMatch
        XCTAssertTrue(crown.waitForExistence(timeout: 15), "worker 终端里没有回 leader 的按钮")
        let title = crown.label.replacingOccurrences(of: "回到 leader：", with: "")
        attach(app, "worker-terminal")
        crown.tap()
        XCTAssertTrue(app.navigationBars.matching(NSPredicate(format: "identifier BEGINSWITH %@", title)).firstMatch
            .waitForExistence(timeout: 10), "没有回到 leader")
        XCTAssertFalse(app.buttons["open-leader"].exists)
    }

    /// 往下滑时底部标签一直都在。
    func testTabsStayWhileScrolling() throws {
        let app = XCUIApplication()
        app.launchArguments = ["-demoMode", "YES", "-appearance", "dark"]
        app.launch()
        XCTAssertTrue(app.buttons["展开 worker"].firstMatch.waitForExistence(timeout: 20))
        app.swipeUp()
        attach(app, "home-scrolled")
        for name in ["会话", "工作空间", "我的"] {
            XCTAssertTrue(app.tabBars.buttons[name].firstMatch.isHittable, "滑动后看不到「\(name)」")
        }
    }

    /// 新建会话时能选运行配置，关掉再打开还记得。
    func testLaunchSheetRemembersProfile() throws {
        continueAfterFailure = false
        let app = XCUIApplication()
        app.launchArguments = ["-demoMode", "YES", "-initialTab", "workspace", "-launchSheet", "api-server", "-appearance", "dark"]
        for round in 0..<2 {
            app.launch()
            let picker = app.buttons["launch-profile-claude"].firstMatch
            XCTAssertTrue(picker.waitForExistence(timeout: 20), "启动面板里没有运行配置")
            if round == 0 {
                picker.tap()
                let option = app.buttons["Claude · 工作账号"].firstMatch
                XCTAssertTrue(option.waitForExistence(timeout: 5))
                option.tap()
            }
            attach(app, "launch-profile-\(round)")
            let chosen = NSPredicate(format: "label CONTAINS '工作账号' OR value CONTAINS '工作账号'")
            expectation(for: chosen, evaluatedWith: picker)
            waitForExpectations(timeout: 5)
            app.terminate()
        }
    }

    private func attach(_ app: XCUIApplication, _ name: String) {
        let shot = XCTAttachment(screenshot: app.screenshot())
        shot.name = name
        shot.lifetime = .keepAlways
        add(shot)
    }
}
