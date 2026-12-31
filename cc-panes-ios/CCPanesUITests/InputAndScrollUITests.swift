import XCTest

/// 终端输入框（回车 = 发送、多行、草稿）与对话页（往回翻不被拽走、标题、草稿）的端到端验证，跑演示数据。
final class InputAndScrollUITests: XCTestCase {
    override func setUp() { continueAfterFailure = false }

    private func launch(_ args: [String]) -> XCUIApplication {
        let app = XCUIApplication()
        app.launchArguments = ["-demoMode", "YES"] + args
        app.launch()
        return app
    }

    private func shot(_ name: String) {
        let attachment = XCTAttachment(screenshot: XCUIScreen.main.screenshot())
        attachment.name = name
        attachment.lifetime = .keepAlways
        add(attachment)
    }

    @MainActor
    func testTerminalReturnSendsAndDraftSurvivesRelaunch() throws {
        let args = ["-openSession", "d-api", "-openSessionTitle", "api-server"]
        var app = launch(args)
        var input = app.descendants(matching: .any)["terminal-input"].firstMatch
        XCTAssertTrue(input.waitForExistence(timeout: 30))
        input.tap()
        input.typeText("hello")
        let singleHeight = input.frame.height
        input.typeText("\n")
        XCTAssertFalse((input.value as? String ?? "").contains("hello"), "回车应发出并清空")

        input.typeText("a long draft that has to wrap onto several lines so that all of it stays visible while typing")
        XCTAssertGreaterThan(input.frame.height, singleHeight * 1.5, "长文字要折成多行")
        shot("terminal-multiline")
        app.terminate()

        app = launch(args)
        input = app.descendants(matching: .any)["terminal-input"].firstMatch
        XCTAssertTrue(input.waitForExistence(timeout: 30))
        XCTAssertTrue((input.value as? String ?? "").contains("a long draft"), "重开 App 草稿还在")
        input.tap()
        input.typeText("\n")
        XCTAssertFalse((input.value as? String ?? "").contains("a long draft"))
    }

    /// 打开有历史的对话：每次都要直接看到最后一条（曾经时不时整页空白）。
    @MainActor
    func testSlashPanelStaysAboveInputAndFilters() throws {
        let app = launch(["-openSession", "d-api", "-openSessionTitle", "api-server"])
        let input = app.descendants(matching: .any)["terminal-input"].firstMatch
        XCTAssertTrue(input.waitForExistence(timeout: 30))
        input.tap()
        app.buttons["terminal-slash"].tap()
        let model = app.buttons["slash-model"]
        XCTAssertTrue(model.waitForExistence(timeout: 5))
        XCTAssertTrue(model.isHittable, "常用命令在最上面，不用划")
        XCTAssertTrue(input.isHittable, "面板不能盖住输入框")
        XCTAssertGreaterThan(model.frame.minY, app.frame.height * 0.2, "面板不能顶到屏幕上方")
        shot("slash-panel")
        app.buttons["terminal-slash"].tap()
        XCTAssertTrue(model.waitForNonExistence(timeout: 5), "再点一下收起")

        input.typeText("/cle")
        let clear = app.buttons["slash-clear"]
        XCTAssertTrue(clear.waitForExistence(timeout: 5))
        XCTAssertFalse(model.exists, "按输入筛选")
        shot("slash-filter")
        clear.tap()
        let cancel = app.alerts.buttons["取消"]
        XCTAssertTrue(cancel.waitForExistence(timeout: 5), "清空前先问")
        cancel.tap()
        XCTAssertEqual(input.value as? String, "/cle", "取消后输入还在")
        clear.tap()
        app.alerts.buttons["执行"].tap()
        XCTAssertTrue(clear.waitForNonExistence(timeout: 5))
        XCTAssertFalse((input.value as? String ?? "").contains("/cle"), "执行后清掉打了一半的命令")
    }

    @MainActor
    func testOpeningChatWithHistoryIsNeverBlank() throws {
        for round in 1...4 {
            let app = launch(["-openChat", "mock-done", "-acpMock", "YES"])
            let last = app.staticTexts.matching(NSPredicate(format: "label CONTAINS '测试已通过'")).firstMatch
            XCTAssertTrue(last.waitForExistence(timeout: 20), "第 \(round) 次打开是空白的")
            XCTAssertTrue(last.isHittable, "第 \(round) 次打开没停在底部")
            app.terminate()
        }
    }

    @MainActor
    func testChatReadingBackShowsReturnButton() throws {
        let app = launch(["-openChat", "mock-live", "-acpMock", "YES"])
        let input = app.descendants(matching: .any)["消息"].firstMatch
        XCTAssertTrue(input.waitForExistence(timeout: 30))
        let allow = app.buttons["允许"].firstMatch
        XCTAssertTrue(allow.waitForExistence(timeout: 20))
        Thread.sleep(forTimeInterval: 1.5) // 等卡片滑入停稳再点
        allow.tap() // 放行后内容继续增长，超过一屏
        XCTAssertTrue(app.buttons["停止本轮"].waitForNonExistence(timeout: 30))
        shot("chat-open")
        let toBottom = app.buttons["chat-to-bottom"]
        XCTAssertFalse(toBottom.exists)
        app.scrollViews.firstMatch.swipeDown(velocity: .fast)
        XCTAssertTrue(toBottom.waitForExistence(timeout: 5), "离开底部要有返回按钮")
        shot("chat-scrolled-up")
        toBottom.tap()
        XCTAssertTrue(toBottom.waitForNonExistence(timeout: 5))
        input.tap()
        input.typeText("not sent yet")
        shot("chat-keyboard")
        XCTAssertFalse(toBottom.exists, "键盘弹出不算往上翻")
        app.navigationBars.buttons.firstMatch.tap()
        XCTAssertTrue(input.waitForNonExistence(timeout: 5))
        shot("home")
    }
}
