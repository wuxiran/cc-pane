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

    private func attach(_ app: XCUIApplication, _ name: String) {
        let shot = XCTAttachment(screenshot: app.screenshot())
        shot.name = name
        shot.lifetime = .keepAlways
        add(shot)
    }
}
