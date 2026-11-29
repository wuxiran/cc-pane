import XCTest
@testable import CCPanes

/// 新建会话默认落在工作空间（桌面口径），项目是可选落点；按键栏按实体键盘自动显隐。
final class LaunchTargetTests: XCTestCase {
    private func workspace(_ json: String) throws -> Workspace {
        try JSONDecoder().decode(Workspace.self, from: Data(json.utf8))
    }

    func testWorkspaceLaunchUsesWorkspacePath() throws {
        let ws = try workspace(#"{"name":"book","path":" /Users/me/book ","projects":[{"id":"p1","path":"/Users/me/book/app"}]}"#)
        let request = try XCTUnwrap(LaunchTarget(workspace: ws).request)
        XCTAssertEqual(request.cwd, "/Users/me/book")
        XCTAssertEqual(request.workspaceName, "book")
        XCTAssertEqual(request.workspacePath, "/Users/me/book")
        XCTAssertEqual(request.title, "book")
    }

    func testWorkspaceWithoutPathFallsBackToFirstLocalProject() throws {
        let ws = try workspace(#"{"name":"w","projects":[{"id":"s","path":"ssh://h/x","ssh":{"host":"h"}},{"id":"p","path":"/a/b"}]}"#)
        let request = try XCTUnwrap(LaunchTarget(workspace: ws).request)
        XCTAssertEqual(request.cwd, "/a/b")
        XCTAssertNil(request.workspacePath)
        XCTAssertEqual(LaunchTarget(workspace: ws).localProjects.map(\.id), ["p"])
    }

    func testWorkspaceWithNothingCannotLaunch() throws {
        let ws = try workspace(#"{"name":"empty","path":"  ","projects":[]}"#)
        XCTAssertNil(LaunchTarget(workspace: ws).request)
        XCTAssertThrowsError(try LaunchTarget(workspace: ws).requireRequest())
    }

    func testProjectIsOptionalOverride() throws {
        let ws = try workspace(#"{"name":"book","path":"/w","projects":[{"id":"p1","path":"/w/app","alias":"App"}]}"#)
        let target = LaunchTarget(computerId: "c", workspace: ws).with(project: ws.projects[0])
        let request = try XCTUnwrap(target.request)
        XCTAssertEqual(request.cwd, "/w/app")
        XCTAssertEqual(request.workspacePath, "/w")
        XCTAssertEqual(request.title, "App")
        XCTAssertNotEqual(target.id, target.with(project: nil).id)
        XCTAssertEqual(target.with(project: nil).request?.cwd, "/w")
    }

    func testKeyBarModeFollowsHardwareKeyboardInAuto() {
        XCTAssertTrue(TerminalKeyBarMode.auto.showsKeyBar(hardwareKeyboard: false))
        XCTAssertFalse(TerminalKeyBarMode.auto.showsKeyBar(hardwareKeyboard: true))
        XCTAssertTrue(TerminalKeyBarMode.always.showsKeyBar(hardwareKeyboard: true))
        XCTAssertFalse(TerminalKeyBarMode.never.showsKeyBar(hardwareKeyboard: false))
    }
}
