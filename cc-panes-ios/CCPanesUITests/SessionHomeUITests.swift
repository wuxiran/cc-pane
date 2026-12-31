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

    /// 「全部历史」：Agent 对话和终端都列出来；开着的行能左右滑，动作与首页一致。
    func testHistoryRowsSwipeBothWays() throws {
        let app = XCUIApplication()
        app.launchArguments = ["-demoMode", "YES", "-appearance", "dark", "-initialTab", "workspace", "-workspaceOpen", "history"]
        app.launch()
        let list = app.collectionViews["session-history"]
        XCTAssertTrue(list.waitForExistence(timeout: 20))
        XCTAssertTrue(list.cells.firstMatch.waitForExistence(timeout: 10))
        shot(app, "history-all")

        func swipe(_ cell: XCUIElement, right: Bool) {
            let from = cell.coordinate(withNormalizedOffset: CGVector(dx: right ? 0.3 : 0.8, dy: 0.5))
            let to = cell.coordinate(withNormalizedOffset: CGVector(dx: right ? 0.65 : 0.4, dy: 0.5))
            from.press(forDuration: 0.05, thenDragTo: to)
        }
        app.buttons["history-filter"].tap()
        app.buttons["只看终端"].tap()
        let live = list.cells.containing(NSPredicate(format: "label CONTAINS '运行中' OR label CONTAINS '空闲'")).firstMatch
        XCTAssertTrue(live.waitForExistence(timeout: 5))
        swipe(live, right: true)
        XCTAssertTrue(app.buttons["置顶"].waitForExistence(timeout: 3) || app.buttons["取消置顶"].exists, "右滑不能变成返回上一页")
        shot(app, "history-swipe-right")
        // 滑开着的行先收回去，再往左滑
        swipe(live, right: false)
        XCTAssertTrue(app.buttons["置顶"].waitForNonExistence(timeout: 3))
        swipe(live, right: false)
        XCTAssertTrue(app.buttons["归档"].waitForExistence(timeout: 3))
        shot(app, "history-swipe-left")

        app.buttons["history-filter"].tap()
        app.buttons["只看 Agent 对话"].tap()
        let chat = list.staticTexts["测试复查"]
        XCTAssertTrue(chat.waitForExistence(timeout: 5))
        shot(app, "history-agents")
        chat.tap()
        XCTAssertTrue(app.navigationBars["测试复查"].waitForExistence(timeout: 8), "点 Agent 对话要能打开")
        shot(app, "history-agent-opened")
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

    private func shot(_ app: XCUIApplication, _ name: String) {
        let attachment = XCTAttachment(screenshot: app.screenshot())
        attachment.name = name
        attachment.lifetime = .keepAlways
        add(attachment)
    }
}
