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

    /// 首页看额度；在跑的 Claude 会话换一份配置后仍停在终端页。
    func testQuotaAndSwitchProfile() throws {
        continueAfterFailure = false
        let app = XCUIApplication()
        app.launchArguments = ["-demoMode", "YES", "-appearance", "dark"]
        app.launch()
        let quota = app.buttons["home-quota"].firstMatch
        XCTAssertTrue(quota.waitForExistence(timeout: 20), "首页没有额度")
        attach(app, "home-quota")
        quota.tap()
        XCTAssertTrue(app.staticTexts["额度"].waitForExistence(timeout: 5))
        attach(app, "quota")
        app.buttons["完成"].firstMatch.tap()

        app.launchArguments += ["-openSession", "d-api"]
        app.launch()
        let more = app.navigationBars.buttons.matching(NSPredicate(format: "label IN {'更多', 'More', 'ellipsis.circle'}")).firstMatch
        XCTAssertTrue(more.waitForExistence(timeout: 20))
        more.tap()
        let entry = app.buttons["切换配置（账号 / 供应商）"].firstMatch
        XCTAssertTrue(entry.waitForExistence(timeout: 5), "终端菜单里没有切换配置")
        entry.tap()
        let work = app.buttons["switch-profile-p-work"].firstMatch
        XCTAssertTrue(work.waitForExistence(timeout: 10))
        attach(app, "switch-profile")
        work.tap()
        app.buttons["切换并接着聊"].firstMatch.tap()
        let gone = NSPredicate(format: "exists == false")
        expectation(for: gone, evaluatedWith: work)
        waitForExpectations(timeout: 15)
        XCTAssertTrue(app.textViews["terminal-input"].firstMatch.waitForExistence(timeout: 10)
            || app.textFields["terminal-input"].firstMatch.exists, "切换后没有留在终端页")
        attach(app, "switched")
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
