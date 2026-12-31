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

    /// 往下滑时左上角的菜单和右下角的「新会话」一直都在；菜单里能去到别处。
    func testMenuAndNewSessionStayWhileScrolling() throws {
        let app = XCUIApplication()
        // 上一次运行可能留下「只看某个工作空间」，这里要看全部
        app.launchArguments = ["-demoMode", "YES", "-appearance", "dark", "-ccpanes.home.workspaceScope", ""]
        app.launch()
        XCTAssertTrue(app.buttons["展开 worker"].firstMatch.waitForExistence(timeout: 20))
        app.swipeUp()
        attach(app, "home-scrolled")
        XCTAssertTrue(app.buttons["new-session"].firstMatch.isHittable, "滑动后看不到「新会话」")
        XCTAssertFalse(app.tabBars.firstMatch.exists, "底部不再有标签栏")
        let menu = app.buttons["open-drawer"].firstMatch
        XCTAssertTrue(menu.isHittable, "滑动后看不到菜单")
        menu.tap()
        for id in ["drawer-all", "drawer-settings", "drawer-search", "drawer-new"] {
            XCTAssertTrue(app.buttons[id].firstMatch.waitForExistence(timeout: 5), "菜单里没有 \(id)")
        }
        attach(app, "home-drawer")
    }

    /// 首页看额度；在跑的 Claude 会话换一份配置后仍停在终端页。
    func testQuotaAndSwitchProfile() throws {
        continueAfterFailure = false
        let app = XCUIApplication()
        app.launchArguments = ["-demoMode", "YES", "-appearance", "dark"]
        app.launch()
        let menu = app.buttons["open-drawer"].firstMatch
        XCTAssertTrue(menu.waitForExistence(timeout: 20))
        menu.tap()
        app.buttons["drawer-settings"].firstMatch.tap()
        let quota = app.buttons["mine-quota"].firstMatch
        XCTAssertTrue(quota.waitForExistence(timeout: 5), "「我的」里没有额度")
        attach(app, "home-quota")
        quota.tap()
        XCTAssertTrue(app.navigationBars["额度"].waitForExistence(timeout: 5))
        attach(app, "quota")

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

    private func shot(_ app: XCUIApplication, _ name: String) {
        let attachment = XCTAttachment(screenshot: app.screenshot())
        attachment.name = name
        attachment.lifetime = .keepAlways
        add(attachment)
    }
}
