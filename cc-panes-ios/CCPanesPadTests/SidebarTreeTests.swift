import XCTest
@testable import CCPanesPad

/// iPad 侧栏树 / 任务分组 /「最近」合并：口径逐条对齐桌面（workspaceTerminals.ts、workspaceDnd.ts、
/// workspace_service.rs 排序律、taskBoardGroups.ts、sessionCardModel.ts）。
final class SidebarTreeTests: XCTestCase {
    private func workspaces(_ json: String) throws -> [Workspace] {
        try JSONDecoder().decode([Workspace].self, from: Data(json.utf8))
    }

    private func snapshot(_ json: String) throws -> LayoutSnapshot {
        try JSONDecoder().decode(LayoutSnapshot.self, from: Data(json.utf8))
    }

    private let list = """
    [
     {"id":"d","name":"default","isDefault":true,"projects":[{"id":"pd","path":"/home"}]},
     {"id":"a","name":"alpha","sortOrder":2,"createdAt":"2026-01-01","projects":[{"id":"pa","path":"/w/alpha"}]},
     {"id":"b","name":"beta","sortOrder":1,"group":"后端","color":"amber","projects":[{"id":"pb","path":"/w/beta"}]},
     {"id":"c","name":"gamma","pinned":true,"sortOrder":5,"projects":[{"id":"pc","path":"/w/gamma"}]},
     {"id":"e","name":"delta","group":" 后端 ","sortOrder":0,"projects":[{"id":"pe","path":"\\\\\\\\wsl$\\\\Ubuntu\\\\w\\\\delta"}]},
     {"id":"x","name":"old","archivedAt":"2026-02-01","projects":[{"id":"px","path":"/w/old"}]},
     {"id":"z","name":"zeta","projects":[]}
    ]
    """

    func testWorkspaceOrderFollowsBackendRule() throws {
        let order = SidebarTree.desktopOrder(try workspaces(list)).map(\.id)
        // 默认 → 有分组（组内 sort_order）→ 未分组：pinned → sort_order → 无 sort_order 殿后
        XCTAssertEqual(order, ["d", "e", "b", "c", "a", "x", "z"])
    }

    func testTreeListsGroupedThenUngroupedAndDropsDefaultAndArchived() throws {
        let tree = SidebarTree.build(computerId: "mac", workspaces: try workspaces(list), groups: [], chats: [],
                                     labels: [:])
        XCTAssertEqual(tree.sections.map(\.id), ["group:后端", SidebarSection.ungroupedKey])
        XCTAssertEqual(tree.sections[0].workspaces.map(\.id), ["e", "b"])
        XCTAssertEqual(tree.sections[1].workspaces.map(\.id), ["c", "a", "z"], "默认与已归档不列出")
        XCTAssertTrue(tree.sections[0].workspaces[0].isWsl, "WSL UNC 路径挂 WSL 徽章")
        XCTAssertEqual(tree.sections[0].workspaces[1].workspace.color, "amber")
    }

    func testNoGroupsRendersFlat() throws {
        let flat = try workspaces(#"[{"id":"a","name":"a","projects":[]},{"id":"b","name":"b","projects":[]}]"#)
        let tree = SidebarTree.build(computerId: "", workspaces: flat, groups: [], chats: [], labels: [:])
        XCTAssertEqual(tree.sections.map(\.id), ["flat"])
    }

    /// 一个标签的多个分屏 leaf 合成一行（×N），状态取最严重，置顶排最前；归属按 workspaceName 精确匹配。
    func testRowsMergeLeavesPerTabAndPinnedFirst() throws {
        let snap = try snapshot("""
        {"payload":{"currentLayoutId":"L","layouts":[{"id":"L","name":"main","rootPane":{"type":"split","children":[
          {"id":"p1","activeTabId":"t1","tabs":[{"id":"t1","title":"alpha (Claude)","contentType":"terminal",
            "projectPath":"/w/alpha","workspaceName":"alpha","cliTool":"claude","activeTerminalPaneId":"l2",
            "terminalRootPane":{"type":"split","children":[
              {"id":"l1","sessionId":"s1","cliTool":"codex","resumeId":"r1"},
              {"id":"l2","sessionId":"s2","cliTool":"claude"}]}}]},
          {"id":"p2","activeTabId":"t2","tabs":[{"id":"t2","title":"手动名","titleRenamed":true,"pinned":true,
            "contentType":"terminal","projectPath":"/w/beta","sessionId":"s3"}]},
          {"id":"p3","activeTabId":"t3","tabs":[{"id":"t3","title":"无主","contentType":"terminal",
            "projectPath":"/nowhere","sessionId":"s4"}]}
        ]}}]}}
        """)
        let running = [
            SessionInfo(sessionId: "s1", status: "idle", lastOutputAt: 1_000, lastPrompt: "另一格"),
            SessionInfo(sessionId: "s2", status: "waitingInput", lastOutputAt: 2_000, lastPrompt: "接着\n改"),
            SessionInfo(sessionId: "s3", status: "thinking", lastOutputAt: 500),
            SessionInfo(sessionId: "s4", status: "idle"),
        ]
        let groups = buildMirrorState(snapshot: snap, running: running, localLaunches: [:], now: .now).groups
        let labels = ["r1": SessionIndexEntry(sessionId: "r1", cliTool: "codex", cwd: "/w/alpha",
                                              firstPrompt: "修一下重连退避", title: "")]
        let ws = try workspaces(list)
        // 把 beta 挪进同一节方便断言：直接看行
        let tree = SidebarTree.build(computerId: "mac", workspaces: ws, groups: groups, chats: [], labels: labels)
        XCTAssertEqual(tree.rows.count, 2, "归属不到工作空间的行丢弃")

        let alpha = try XCTUnwrap(tree.nodes.first { $0.id == "a" }?.rows.first)
        XCTAssertEqual(alpha.sessionCount, 2)
        XCTAssertEqual(alpha.status, .waitingInput, "取各 leaf 中最严重的")
        XCTAssertEqual(alpha.primary.targetId, "s2", "点按打开聚焦的 leaf")
        XCTAssertEqual(alpha.lastPrompt, "你：接着 改", "跟着点按会打开的那一格")
        XCTAssertEqual(alpha.engines, ["codex", "claude"], "最近输出的引擎在右")
        XCTAssertEqual(alpha.title, "修一下重连退避", "提炼标题为空时用首条提问")
        XCTAssertEqual(alpha.resumeId, "r1")
        XCTAssertEqual(alpha.projectName, "alpha")

        let beta = try XCTUnwrap(tree.nodes.first { $0.id == "b" }?.rows.first)
        XCTAssertEqual(beta.title, "手动名")
        XCTAssertNil(beta.lastPrompt)
        XCTAssertTrue(beta.pinned)
        XCTAssertEqual(beta.status, .thinking)
    }

    func testPinnedRowsSortFirstStably() {
        func row(_ id: String, pinned: Bool) -> SidebarRow {
            let item = DeckItem(kind: .terminal, targetId: id, title: id)
            return SidebarRow(id: id, kind: .terminal, items: [item], primary: item, title: id, projectName: "",
                              engines: [], pinned: pinned)
        }
        let sorted = SidebarTree.pinnedFirst([row("a", pinned: false), row("b", pinned: true),
                                              row("c", pinned: false), row("d", pinned: true)])
        XCTAssertEqual(sorted.map(\.id), ["b", "d", "a", "c"])
    }

    func testStatusSeverityAndPresentation() {
        XCTAssertEqual(DesktopStatus.worst([.idle, .error, .waitingInput, nil]), .error)
        XCTAssertEqual(DesktopStatus(raw: "toolRunning"), .toolRunning)
        XCTAssertNil(DesktopStatus(raw: "weird"))
        XCTAssertEqual(DesktopStatus(raw: "idle", exited: true), .exited)
        XCTAssertFalse(DesktopStatus.idle.filled)
        XCTAssertEqual(DesktopStatus.waitingInput.shape, .diamond)
        XCTAssertEqual(DesktopStatus.waitingInput.label, "等待授权")
    }

    func testProjectAvatarMatchesDesktop() {
        XCTAssertEqual(ProjectAvatar.initials("cc-pane"), "CP")
        XCTAssertEqual(ProjectAvatar.initials("sub2api-product"), "S2")
        XCTAssertEqual(ProjectAvatar.initials("WeChatBot"), "WC")
        XCTAssertEqual(ProjectAvatar.initials("vms"), "VM")
        XCTAssertEqual(ProjectAvatar.initials("中文项目"), "中")
        // FNV-1a 与桌面同值（参考值由 JS 口径算出）
        XCTAssertEqual(ProjectAvatar.stableHash("cc-pane"), 3_976_372_900)
        XCTAssertEqual(ProjectAvatar.tint("CC-Pane "), .amber)
    }

    func testCompactRelativeTime() {
        let now = Date(timeIntervalSince1970: 1_000_000)
        XCTAssertEqual(SidebarText.compactRelative(now.addingTimeInterval(-30), now: now), "刚刚")
        XCTAssertEqual(SidebarText.compactRelative(now.addingTimeInterval(-300), now: now), "5m")
        XCTAssertEqual(SidebarText.compactRelative(now.addingTimeInterval(-3 * 3600), now: now), "3h")
        XCTAssertEqual(SidebarText.compactRelative(now.addingTimeInterval(-2 * 86400), now: now), "2d")
    }

    func testTaskBoardGroupsByWhoseTurn() {
        func row(_ id: String, _ status: DesktopStatus?, at: TimeInterval?) -> SidebarRow {
            let item = DeckItem(kind: .terminal, targetId: id, title: id)
            return SidebarRow(id: id, kind: .terminal, items: [item], primary: item, title: id, projectName: "",
                              status: status, engines: [], lastActivity: at.map { Date(timeIntervalSince1970: $0) })
        }
        let groups = TaskBoardGroups.build([
            row("idle", .idle, at: 1), row("wait-late", .waitingInput, at: 50), row("err", .error, at: 100),
            row("wait-early", .waitingInput, at: 10), row("busy", .toolRunning, at: 5), row("none", nil, at: nil),
        ])
        XCTAssertEqual(groups.needsYou.map(\.id), ["wait-early", "wait-late", "err"], "等得最久的在最上")
        XCTAssertEqual(groups.working.map(\.id), ["busy"])
        XCTAssertEqual(groups.settled.map(\.id), ["idle", "none"])
    }

    func testRecentMergesIndexAndChatsNewestFirst() {
        let index = [
            SessionIndexEntry(sessionId: "s-old", cliTool: "claude", cwd: "/w", firstPrompt: "<x>\n# 旧的", mtimeMs: 1_000),
            SessionIndexEntry(sessionId: "s-blank", cliTool: "codex", cwd: "/w", mtimeMs: 9_000),
            SessionIndexEntry(sessionId: "s-new", cliTool: "codex", cwd: "/w", title: "新的", mtimeMs: 5_000),
        ]
        let chats = [AcpHistoryEntry(acpSessionId: "c1", engineId: "claude", cwd: "/w", title: "对话", updatedAt: 3)]
        let merged = RecentSession.merge(index: index, chats: chats)
        XCTAssertEqual(merged.map(\.id), ["s:s-new", "c:c1", "s:s-old"], "读不出标题的不列；秒级时间归一到毫秒")
        XCTAssertEqual(merged.last?.title, "旧的")
        XCTAssertEqual(merged.first?.resumeCommand, "codex resume s-new")
        XCTAssertEqual(merged.first?.resumableTool, .codex)
    }
}
