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

    func testWorkspaceWithNothingCannotLaunch() async throws {
        let ws = try workspace(#"{"name":"empty","path":"  ","projects":[]}"#)
        XCTAssertNil(LaunchTarget(workspace: ws).request)
        do {
            _ = try await LaunchTarget(workspace: ws).requireRequest(.claude, api: nil)
            XCTFail("没有落点不能启动")
        } catch { XCTAssertTrue(error is LaunchUnavailableError) }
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

    /// Agent 对话：未指定工作空间 → Agent Chat 常驻工作空间 → 默认工作空间（桌面 residentAgentChatCwd）；
    /// 不可启动 / 已归档的不进候选；项目可选。
    func testChatDefaultsToAgentChatWorkspaceAndProjectIsOptional() throws {
        let book = try workspace(#"{"name":"book","path":"/w","projects":[{"id":"p1","path":"/w/app"}]}"#)
        let empty = try workspace(#"{"name":"empty","projects":[]}"#)
        let old = try workspace(#"{"name":"old","path":"/o","archivedAt":"2026-01-01","projects":[]}"#)
        let home = try workspace(#"{"name":"default","path":"/d","isDefault":true,"projects":[]}"#)
        let chat = try workspace(#"{"name":"agent-chat","path":"/ac","isAgentChat":true,"projects":[]}"#)
        let all = [book, empty, old, home, chat]
        XCTAssertEqual(LaunchTarget.chatWorkspaces(all).map(\.name), ["agent-chat", "book", "default"])
        XCTAssertEqual(LaunchTarget.defaultChatWorkspace(all)?.name, "agent-chat")
        XCTAssertEqual(LaunchTarget.defaultChatWorkspace([book, home])?.name, "default")
        XCTAssertEqual(LaunchTarget.defaultChatWorkspace([empty, book])?.name, "book")
        XCTAssertNil(LaunchTarget.defaultChatWorkspace([empty, old]))
        XCTAssertEqual(chat.launchLabel, "Agent Chat")
        let target = LaunchTarget(computerId: "c", workspace: book)
        XCTAssertEqual(target.chatCwd, "/w")
        XCTAssertEqual(target.with(project: book.projects[0]).chatCwd, "/w/app")
    }

    func testKeyBarModeFollowsHardwareKeyboardInAuto() {
        XCTAssertTrue(TerminalKeyBarMode.auto.showsKeyBar(hardwareKeyboard: false))
        XCTAssertFalse(TerminalKeyBarMode.auto.showsKeyBar(hardwareKeyboard: true))
        XCTAssertTrue(TerminalKeyBarMode.always.showsKeyBar(hardwareKeyboard: true))
        XCTAssertFalse(TerminalKeyBarMode.never.showsKeyBar(hardwareKeyboard: false))
    }
}
