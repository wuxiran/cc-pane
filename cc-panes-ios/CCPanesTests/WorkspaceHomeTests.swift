import XCTest
@testable import CCPanes

/// 工作区改版的纯逻辑：会话行与活会话对账、归属、工作空间排序、筛选、按天分组。
final class WorkspaceHomeTests: XCTestCase {
    private func workspaces(_ json: String) throws -> [Workspace] {
        try JSONDecoder().decode([Workspace].self, from: Data(json.utf8))
    }

    private func entry(_ id: String, cwd: String, title: String? = "t", workspace: String? = nil,
                       summary: String = "", prompt: String = "", cli: String = "claude",
                       at: Int64 = 0) -> SessionIndexEntry {
        SessionIndexEntry(sessionId: id, cliTool: cli, cwd: cwd, workspaceName: workspace, firstPrompt: prompt,
                          title: title, lastSummary: summary, mtimeMs: at)
    }

    private func card(_ pty: String, status: String = "active") -> MirrorCard {
        MirrorCard(sessionId: pty, title: pty, info: SessionInfo(sessionId: pty, status: status))
    }

    private func record(resume: String?, pty: String?, path: String? = nil, workspace: String? = nil,
                        at: String? = nil) -> LaunchRecord {
        LaunchRecord(projectPath: path, ptySessionId: pty, workspaceName: workspace, launchedAt: at,
                     resumeSessionId: resume)
    }

    private func row(_ entry: SessionIndexEntry) -> SessionRow {
        SessionRow(computerId: "c", entry: entry, title: entry.displayTitle, live: nil)
    }

    // MARK: environments

    private func indexed(_ id: String, file: String?, account: String? = nil) -> SessionIndexEntry {
        var e = entry(id, cwd: "/w")
        e.filePath = file
        e.providerAccountName = account
        return e
    }

    private func launch(_ resume: String, profile: String?, at: String) -> LaunchRecord {
        LaunchRecord(cliTool: "claude", launchedAt: at, resumeSessionId: resume, launchProfileId: profile)
    }

    private let envProfiles = [
        LaunchProfileOption(id: "rec", name: "Claude · reclaude", alias: "reclaude"),
        LaunchProfileOption(id: "q", name: "Claude · qlaude"),
        LaunchProfileOption(id: "d", name: "Claude Local YOLO"),
    ]

    func testEnvironmentUsesTheLatestRecordedProfile() {
        let index = [indexed("a", file: "/h/.rec/config/projects/p/a.jsonl")]
        let history = [launch("a", profile: "q", at: "2026-01-01T00:00:00Z"),
                       launch("a", profile: "rec", at: "2026-01-02T00:00:00Z"),
                       launch("a", profile: nil, at: "2026-01-03T00:00:00Z")]
        let env = WorkspaceHome.environments(index: index, history: history, profiles: envProfiles)
        XCTAssertEqual(env["a"], "reclaude")
    }

    func testEnvironmentShortLabelDropsTheCliPrefix() {
        let index = [indexed("a", file: nil), indexed("b", file: nil)]
        let history = [launch("a", profile: "q", at: "1"), launch("b", profile: "d", at: "1")]
        let env = WorkspaceHome.environments(index: index, history: history, profiles: envProfiles)
        XCTAssertEqual(env["a"], "qlaude")
        XCTAssertEqual(env["b"], "Local YOLO")
    }

    func testEnvironmentFollowsTheDataDirectoryOnlyWhenItHasOneProfile() {
        let index = [indexed("a", file: "/h/.rec/config/projects/p/a.jsonl"),
                     indexed("b", file: "/h/.rec/config/projects/p/b.jsonl"),
                     indexed("c", file: "/h/.claude/projects/p/c.jsonl"),
                     indexed("d", file: "/h/.claude/projects/p/d.jsonl"),
                     indexed("e", file: "/h/.claude/projects/p/e.jsonl")]
        let history = [launch("a", profile: "rec", at: "1"), launch("c", profile: "q", at: "1"),
                       launch("d", profile: "d", at: "1")]
        let env = WorkspaceHome.environments(index: index, history: history, profiles: envProfiles)
        XCTAssertEqual(env["b"], "reclaude")
        XCTAssertNil(env["e"], "两份配置共用的目录不猜")
    }

    func testEnvironmentIgnoresDeletedProfilesAndFallsBackToTheAccount() {
        let index = [indexed("a", file: nil, account: "工作账号"), indexed("b", file: nil)]
        let history = [launch("a", profile: "gone", at: "1"), launch("b", profile: "gone", at: "1")]
        let env = WorkspaceHome.environments(index: index, history: history, profiles: envProfiles)
        XCTAssertEqual(env["a"], "工作账号")
        XCTAssertNil(env["b"])
    }

    func testMetaShowsTheEnvironmentAfterTheCli() {
        var r = row(entry("a", cwd: "/w"))
        r.environment = "reclaude"
        XCTAssertEqual(WorkspaceHome.meta(r, showPlace: false), "Claude · reclaude")
        XCTAssertTrue(WorkspaceHome.matches(r, "reclaude"))
    }

    // MARK: rows

    func testRowsSortByLastActivityAndDropUntitled() {
        let rows = WorkspaceHome.rows(computerId: "c", index: [
            entry("old", cwd: "/w/a", at: 1_000),
            entry("blank", cwd: "/w/a", title: nil, at: 9_000),
            entry("new", cwd: "/w/a", at: 5_000),
            entry("new", cwd: "/w/a", title: "dup", at: 7_000),
        ], history: [], cards: [])
        XCTAssertEqual(rows.map(\.entry.sessionId), ["new", "old"])
        XCTAssertEqual(rows.first?.id, "c|new")
    }

    func testRowIsLiveOnlyWhenItsPtySessionStillRuns() {
        let history = [record(resume: "r-live", pty: "pty-1"), record(resume: "r-dead", pty: "pty-2"),
                       record(resume: "r-gone", pty: "pty-3")]
        let rows = WorkspaceHome.rows(computerId: "c", index: [
            entry("r-live", cwd: "/w", at: 3), entry("r-dead", cwd: "/w", at: 2), entry("r-gone", cwd: "/w", at: 1),
        ], history: history, cards: [card("pty-1", status: "waitingInput"), card("pty-2", status: "exited")])
        XCTAssertEqual(rows.map { $0.phase }, [.waiting, nil, nil])
        XCTAssertEqual(rows.map(WorkspaceHome.statusText), ["等你回复", "可续接", "可续接"])
    }

    func testNewestLaunchRecordWinsWhenASessionWasResumedTwice() {
        // 启动历史按时间倒序：同一个 resume id 续接过两次时，活着的是最近那次的 PTY
        let history = [record(resume: "r", pty: "pty-new"), record(resume: "r", pty: "pty-old")]
        let rows = WorkspaceHome.rows(computerId: "c", index: [entry("r", cwd: "/w")], history: history,
                                      cards: [card("pty-new")])
        XCTAssertEqual(rows.first?.live?.sessionId, "pty-new")
    }

    /// 回归：同一个对话被续接过多次、启动记录顺序不定时，只要任何一个 PTY 还活着就不能当成已结束
    /// （否则手机会再续接一份，同一个对话分叉成好几个终端）。
    func testAnyLivePtyOfAResumedConversationCountsAsLive() {
        let history = [record(resume: "conv", pty: "dead-1"), record(resume: "conv", pty: "phone-copy"),
                       record(resume: "conv", pty: "desktop")]
        var desktop = card("desktop")
        desktop.tab = LayoutTabMeta(tabId: "tab-1", resumeId: "conv")
        let rows = WorkspaceHome.rows(computerId: "c", index: [entry("conv", cwd: "/w")], history: history,
                                      cards: [card("phone-copy"), desktop, card("dead-1", status: "exited")])
        XCTAssertEqual(rows.first?.live?.sessionId, "desktop", "电脑布局里的那个优先")
    }

    func testLayoutTabResumeIdAloneIsEnough() {
        var desktop = card("pty-x")
        desktop.tab = LayoutTabMeta(tabId: "tab-1", resumeId: "conv")
        let rows = WorkspaceHome.rows(computerId: "c", index: [entry("conv", cwd: "/w")], history: [], cards: [desktop])
        XCTAssertEqual(rows.first?.live?.sessionId, "pty-x")
    }

    func testSummaryFallsBackToFirstPromptUnlessItIsAlreadyTheTitle() {
        XCTAssertEqual(row(entry("a", cwd: "/w", summary: "## 进展\n做完了")).summary, "进展")
        XCTAssertEqual(row(entry("b", cwd: "/w", prompt: "第一句")).summary, "第一句")
        XCTAssertEqual(row(entry("c", cwd: "/w", title: nil, prompt: "第一句")).summary, "")
    }

    func testOnlyClaudeAndCodexResume() {
        XCTAssertEqual(row(entry("a", cwd: "/w", cli: "codex")).resumableTool, .codex)
        XCTAssertNil(row(entry("b", cwd: "/w", cli: "gemini")).resumableTool)
        XCTAssertNil(row(entry("c", cwd: "/w", cli: "none")).resumableTool)
        XCTAssertEqual(WorkspaceHome.statusText(row(entry("b", cwd: "/w", cli: "gemini"))), "已结束")
    }

    // MARK: belonging

    func testBelongsByWorkspacePathProjectPathThenName() throws {
        let list = try workspaces(#"""
        [{"id":"w1","name":"book","path":"/Users/me/book","projects":[{"id":"p1","path":"/Users/me/code/app"}]},
         {"id":"w2","name":"other","projects":[{"id":"p2","path":"/Users/me/code/ap"}]}]
        """#)
        let inRoot = row(entry("a", cwd: "/Users/me/book"))
        let inProject = row(entry("b", cwd: "/Users/me/code/app/src"))
        let byName = row(entry("c", cwd: "/elsewhere", workspace: "other"))
        XCTAssertTrue(WorkspaceHome.belongs(inRoot, to: list[0]))
        XCTAssertTrue(WorkspaceHome.belongs(inProject, to: list[0]))
        // /Users/me/code/app 不是 /Users/me/code/ap 的子目录
        XCTAssertFalse(WorkspaceHome.belongs(inProject, to: list[1]))
        XCTAssertTrue(WorkspaceHome.belongs(byName, to: list[1]))
        XCTAssertFalse(WorkspaceHome.belongs(byName, to: list[0]))
    }

    // MARK: ordering

    func testRecentSortPutsPinnedFirstThenLastUsedThenName() throws {
        let list = try workspaces(#"""
        [{"id":"a","name":"alpha","projects":[{"id":"pa","path":"/w/alpha"}]},
         {"id":"b","name":"beta","projects":[{"id":"pb","path":"/w/beta"}]},
         {"id":"c","name":"gamma","pinned":true,"projects":[{"id":"pc","path":"/w/gamma"}]},
         {"id":"d","name":"delta","projects":[{"id":"pd","path":"/w/delta"}]}]
        """#)
        let rows = [row(entry("s", cwd: "/w/beta", at: 5_000))]
        let history = [record(resume: nil, pty: nil, path: "/w/delta", at: "2026-11-30T00:00:00.123456+00:00")]
        let used = WorkspaceHome.lastUsed(list, rows: rows, history: history)
        XCTAssertEqual(used["b"], 5_000)
        XCTAssertNotNil(used["d"])
        XCTAssertNil(used["a"])
        XCTAssertEqual(WorkspaceHome.ordered(list, lastUsed: used, sort: .recent).map(\.id), ["c", "d", "b", "a"])
        XCTAssertEqual(WorkspaceHome.ordered(list, lastUsed: used, sort: .name).map(\.id), ["c", "a", "b", "d"])
    }

    // MARK: filtering

    func testQueryMatchesTitleSummaryPlaceAndProjects() throws {
        let list = try workspaces(#"[{"id":"w","name":"infra","projects":[{"id":"p","path":"/w/api-server"}]}]"#)
        let hit = row(entry("a", cwd: "/w/api-server", title: "限流改造", workspace: "infra", summary: "令牌桶完成"))
        XCTAssertEqual(WorkspaceHome.normalizedQuery("  API \n"), "api")
        XCTAssertTrue(WorkspaceHome.matches(hit, "限流"))
        XCTAssertTrue(WorkspaceHome.matches(hit, "令牌桶"))
        XCTAssertTrue(WorkspaceHome.matches(hit, "infra"))
        XCTAssertFalse(WorkspaceHome.matches(hit, "nope"))
        XCTAssertTrue(WorkspaceHome.matches(hit, ""))
        XCTAssertTrue(WorkspaceHome.matches(list[0], "api"))
        XCTAssertFalse(WorkspaceHome.matches(list[0], "ios"))
    }

    func testLiveSummaryNamesTheMostUrgentKind() {
        XCTAssertEqual(WorkspaceHome.liveSummary([.running, .waiting, .idle]), "1 等你")
        XCTAssertEqual(WorkspaceHome.liveSummary([.running, .running, .idle]), "2 在跑")
        XCTAssertEqual(WorkspaceHome.liveSummary([.idle]), "1 空闲")
        XCTAssertEqual(WorkspaceHome.liveSummary([]), "")
        // 出错的不算「在跑」
        XCTAssertEqual(WorkspaceHome.liveSummary([.running, .failed]), "1 出错")
    }

    // MARK: day groups

    func testDayGroupsLabelTodayYesterdayAndOlder() throws {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = try XCTUnwrap(TimeZone(identifier: "Asia/Shanghai"))
        let now = try XCTUnwrap(calendar.date(from: DateComponents(year: 2026, month: 1, day: 2, hour: 9)))
        func ms(_ hoursAgo: Double) -> Int64 { Int64(now.addingTimeInterval(-hoursAgo * 3600).timeIntervalSince1970 * 1000) }
        let rows = [ms(1), ms(8), ms(10), ms(40), ms(24 * 5)].enumerated().map { i, at in
            row(entry("s\(i)", cwd: "/w", at: at))
        }
        let groups = WorkspaceHome.dayGroups(rows, now: now, calendar: calendar)
        // 09:00 往前 10 小时已是昨天 23:00；40 小时前是 12 月 31 日（跨年带年份）
        XCTAssertEqual(groups.map(\.label), ["今天", "昨天", "2025年12月31日", "2025年12月28日"])
        XCTAssertEqual(groups.map(\.rows.count), [2, 1, 1, 1])
    }
}
