import XCTest

/// 终端按键栏「更多」面板（演示模式，阅读排版）：打开面板、固定一个键到按键栏、粘滞 ⌃ + 键盘字母。
@MainActor
final class MoreKeysUITests: XCTestCase {
    func testMorePanelPinAndStickyControl() throws {
        continueAfterFailure = false
        let app = XCUIApplication()
        app.launchArguments = ["-demoMode", "YES", "-openSession", "d-api", "-openSessionTitle", "api-server",
                               "-appearance", "dark", "-ccpanes.terminal.pinnedKeys.v1", "()"]
        app.launch()
        let more = app.buttons["terminal-more-keys"]
        XCTAssertTrue(more.waitForExistence(timeout: 20), "按键栏末尾没有「更多」")
        // 「更多」在按键栏最右边，窄屏上要先把这一排往左滑才露出来
        let bar = app.scrollViews.containing(.button, identifier: "terminal-more-keys").firstMatch
        let width = app.windows.firstMatch.frame.width
        for _ in 0..<3 where more.frame.maxX > width { bar.swipeLeft() }
        XCTAssertLessThanOrEqual(more.frame.maxX, width, "按键栏滑到头也露不出「更多」")
        more.tap()

        let escEsc = app.buttons["more-key-cc-esc-esc"]
        XCTAssertTrue(escEsc.waitForExistence(timeout: 5), "Claude 会话：Claude Code 组在面板里")
        attach(app, "more-panel")
        // 长按 → 固定到按键栏
        escEsc.press(forDuration: 1.0)
        let pin = app.buttons["固定到按键栏"]
        XCTAssertTrue(pin.waitForExistence(timeout: 5))
        pin.tap()
        // 锁定 ⌃：面板关闭，按键栏出现锁定标记
        app.buttons["more-key-mod-ctrl"].tap()
        XCTAssertTrue(app.buttons["pinned-key-cc-esc-esc"].waitForExistence(timeout: 5), "固定的键出现在按键栏")
        let chip = app.buttons.matching(NSPredicate(format: "label BEGINSWITH 'Control 已锁定'")).firstMatch
        XCTAssertTrue(chip.waitForExistence(timeout: 5), "⌃ 锁定标记")
        // 键盘上敲 c：发 ⌃C，不进输入框
        let field = app.descendants(matching: .any)["terminal-input"].firstMatch
        field.tap()
        field.typeText("c")
        XCTAssertFalse(chip.exists, "用掉后自动解锁")
        let value = field.value as? String ?? ""
        XCTAssertFalse(value.hasSuffix("c"), "字母没有进输入框：\(value)")
        attach(app, "more-pinned")
    }

    private func attach(_ app: XCUIApplication, _ name: String) {
        let shot = XCTAttachment(screenshot: app.screenshot())
        shot.name = name
        shot.lifetime = .keepAlways
        add(shot)
    }
}
