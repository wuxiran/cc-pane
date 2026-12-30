import XCTest

/// 点会话提醒打开对应终端：App 在前台 / 退到后台（热）/ 已被杀（冷）三种状态。
///
/// 演示模式（`-demoMode YES`，进程内假电脑，不联网），会话 `d-ios` = 演示里的「ios-app (Claude)」。
/// 通知来源两种：
/// - 默认：App 用调试参数 `-debugAlertSession/-debugAlertDelay` 自己排一条本地提醒（userInfo 与真实提醒相同）；
/// - 设了环境变量 `TEST_RUNNER_PUSH_DIR=<目录>`：测试在目录里写 `push-request`，由宿主脚本
///   （`scripts/notification-tap-push.sh`）用 `xcrun simctl push` 投一条与电脑端 APNs 同形的远程推送。
///
/// 运行：xcodebuild test -scheme CCPanesUIShots -only-testing:CCPanesUITests/NotificationTapUITests …
@MainActor
final class NotificationTapUITests: XCTestCase {
    private let session = "d-ios"
    private var springboard: XCUIApplication { XCUIApplication(bundleIdentifier: "com.apple.springboard") }
    private var pushDir: String? { ProcessInfo.processInfo.environment["PUSH_DIR"] }

    func testTapWhileForeground() throws {
        let app = launch(alertDelay: 16) // 要晚于首次授权框的等待
        // 先待在别的 tab（工作区），通知点开后必须切到终端 tab 打开会话
        app.tabBars.buttons["工作区"].firstMatch.tapIfExists()
        try deliver()
        tapNotification()
        assertTerminalOpen(app)
    }

    func testTapWhileBackgrounded() throws {
        let app = launch(alertDelay: 15)
        XCUIDevice.shared.press(.home)
        XCTAssertTrue(app.wait(for: .runningBackground, timeout: 10) || app.state == .runningBackgroundSuspended)
        try deliver()
        tapNotification()
        assertTerminalOpen(app)
    }

    func testTapWhileKilled() throws {
        let app = launch(alertDelay: 15)
        app.terminate()
        try deliver()
        tapNotification()
        assertTerminalOpen(app)
    }

    // MARK: -

    /// Agent 对话的提醒：点开进对话页，不是终端页。
    func testTapChatAlertOpensChat() throws {
        try XCTSkipIf(pushDir != nil, "只测本地提醒")
        let app = launch(alertDelay: 12, extra: ["-debugAlertSession", "demo-chat-review", "-debugAlertChatEngine", "codex"])
        tapNotification()
        let input = app.descendants(matching: .any)["消息"].firstMatch
        XCTAssertTrue(input.waitForExistence(timeout: 20), "点通知后没有打开对话页")
        XCTAssertFalse(app.descendants(matching: .any)["terminal-input"].exists)
    }

    private func launch(alertDelay: Int, extra: [String] = []) -> XCUIApplication {
        continueAfterFailure = false
        let app = XCUIApplication()
        var args = ["-demoMode", "YES", "-enableSessionAlerts", "YES", "-initialTab", "workspace", "-appearance", "dark"]
        if pushDir == nil { args += ["-debugAlertSession", session, "-debugAlertDelay", "\(alertDelay)"] }
        app.launchArguments = args + extra
        app.launch()
        allowNotificationsIfAsked()
        XCTAssertTrue(app.tabBars.firstMatch.waitForExistence(timeout: 15), "没进首页")
        return app
    }

    /// 首次启动的系统授权框（「允许」）。
    private func allowNotificationsIfAsked() {
        let alert = springboard.alerts.firstMatch
        guard alert.waitForExistence(timeout: 10) else { return }
        for label in ["允许", "Allow"] where alert.buttons[label].exists {
            alert.buttons[label].tap()
            return
        }
    }

    /// 远程推送模式：让宿主脚本投递；本地模式：App 启动时已排好，什么都不用做。
    private func deliver() throws {
        guard let pushDir else { return }
        let request = URL(fileURLWithPath: pushDir).appendingPathComponent("push-request")
        try session.write(to: request, atomically: true, encoding: .utf8)
        let deadline = Date().addingTimeInterval(20)
        while FileManager.default.fileExists(atPath: request.path), Date() < deadline {
            Thread.sleep(forTimeInterval: 0.3)
        }
        XCTAssertFalse(FileManager.default.fileExists(atPath: request.path), "宿主脚本没有投递推送")
    }

    /// 点横幅；横幅已收起就下拉通知中心再点。
    private func tapNotification() {
        // 只认通知正文（不能匹配「CC-Panes」：主屏幕上的 App 图标也叫这个，点到图标只是普通启动）
        let predicate = NSPredicate(format: "label CONTAINS %@", "需要你输入")
        let banner = springboard.descendants(matching: .any).matching(predicate).firstMatch
        let found = banner.waitForExistence(timeout: 20)
        let tree = XCTAttachment(string: springboard.debugDescription)
        tree.name = "springboard"
        tree.lifetime = .keepAlways
        add(tree)
        if found, banner.isHittable {
            banner.tap()
            return
        }
        let top = springboard.coordinate(withNormalizedOffset: CGVector(dx: 0.2, dy: 0.005))
        top.press(forDuration: 0.1, thenDragTo: springboard.coordinate(withNormalizedOffset: CGVector(dx: 0.2, dy: 0.7)))
        let item = springboard.descendants(matching: .any).matching(predicate).firstMatch
        XCTAssertTrue(item.waitForExistence(timeout: 10), "通知中心里没有这条提醒")
        item.tap()
    }

    /// 终端页导航栏标题 = 会话标题（镜像已拉到）或通知标题（还没拉到时的兜底）。
    private func assertTerminalOpen(_ app: XCUIApplication) {
        XCTAssertTrue(app.wait(for: .runningForeground, timeout: 15), "App 没回到前台")
        let predicate = NSPredicate(format: "identifier BEGINSWITH %@ OR identifier == %@", "ios-app", "调试提醒")
        let bar = app.navigationBars.matching(predicate).firstMatch
        let opened = bar.waitForExistence(timeout: 15)
        let shot = XCTAttachment(screenshot: app.screenshot())
        shot.lifetime = .keepAlways
        add(shot)
        XCTAssertTrue(opened, "点通知后没有打开会话终端")
    }
}

private extension XCUIElement {
    func tapIfExists() {
        if waitForExistence(timeout: 3) { tap() }
    }
}
