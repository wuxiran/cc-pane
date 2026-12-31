import XCTest
@testable import CCPanes

/// 标签定时任务（docs/127）：契约解码 / 请求编码、规则 ↔ 草稿、摘要、旧版电脑端隐藏、结束会话前的提醒。
final class TabScheduleTests: XCTestCase {
    private var calendar: Calendar = {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = TimeZone(identifier: "Asia/Shanghai")!
        return calendar
    }()
    /// 2026-12-30 17:00（上海，周三）。
    private let now = Date(timeIntervalSince1970: 1_798_621_200)

    private static func json(id: String = "ts-1", tabId: String = "tab-1", extra: String = "") -> String {
        """
        {"id":"\(id)","tabId":"\(tabId)","tabTitle":"修 bug","tabKind":"terminal","paneId":null,"sessionId":"s-1",
         "projectPath":"/x","cliTool":"claude","name":null,"prompt":"继续检查 CI",
         "rule":{"kind":"interval","every":30,"unit":"minutes","days":[]},
         "options":{"window":null,"startDate":null,"endDate":null,"maxRuns":null,"missed":"catch_up","overlap":"skip"},
         "enabled":true,"nextRunAt":"2026-12-30T10:00:00.000Z","queuedFor":null,"runRequestedAt":null,"lastRunAt":null,
         "runCount":0,"closedAt":null,"createdBy":"user","createdAt":"2026-12-30T09:00:00.000Z",
         "updatedAt":"2026-12-30T09:00:00.000Z","active":true,"summary":"每 30 分钟","recentRuns":[]\(extra)}
        """
    }

    private func schedule(_ text: String = json()) throws -> TabSchedule {
        try JSONDecoder().decode(TabSchedule.self, from: Data(text.utf8))
    }

    private func object(_ value: some Encodable) throws -> NSDictionary {
        try XCTUnwrap(try JSONSerialization.jsonObject(with: JSONEncoder().encode(value)) as? NSDictionary)
    }

    // MARK: 契约

    func testDecodesContractSample() throws {
        let item = try schedule()
        XCTAssertEqual(item.rule, .interval(every: 30, unit: .minutes, days: []))
        XCTAssertEqual(item.options, TabScheduleOptions())
        XCTAssertTrue(item.active)
        XCTAssertEqual(item.title, "继续检查 CI")
        XCTAssertEqual(TabScheduleText.state(item, now: now, calendar: calendar), "下次 今天 18:00")
        XCTAssertNil(TabScheduleText.lastResult(item))
    }

    func testDecodesEveryRuleKindAndRoundTrips() throws {
        let cases: [(String, TabScheduleRule)] = [
            (#"{"kind":"interval","every":2,"unit":"hours"}"#, .interval(every: 2, unit: .hours, days: [])),
            (#"{"kind":"daily","times":["09:00"]}"#, .daily(times: ["09:00"])),
            (#"{"kind":"weekly","days":[1,3],"times":["09:00"]}"#, .weekly(days: [1, 3], times: ["09:00"])),
            (#"{"kind":"monthly","day":31,"times":["09:00"]}"#, .monthly(day: 31, times: ["09:00"])),
            (#"{"kind":"once","at":"2027-01-02T08:30"}"#, .once(at: "2027-01-02T08:30")),
            (#"{"kind":"cron","expr":"0 9 * * 1-5"}"#, .cron(expr: "0 9 * * 1-5")),
        ]
        for (text, rule) in cases {
            XCTAssertEqual(try JSONDecoder().decode(TabScheduleRule.self, from: Data(text.utf8)), rule)
            XCTAssertEqual(try JSONDecoder().decode(TabScheduleRule.self, from: JSONEncoder().encode(rule)), rule)
        }
    }

    func testUnknownRuleIsListedButNotEditable() throws {
        let text = Self.json().replacingOccurrences(of: #"{"kind":"interval","every":30,"unit":"minutes","days":[]}"#,
                                                    with: #"{"kind":"sunrise","offset":5}"#)
        let item = try schedule(text)
        XCTAssertFalse(item.rule.isEditable)
        XCTAssertEqual(item.summaryText, "每 30 分钟", "认不得的规则用电脑端的摘要")
    }

    func testRunStatusesAndLastResult() throws {
        let run = #","recentRuns":[{"id":"r1","scheduleId":"ts-1","tabId":"tab-1","scheduledFor":"2026-12-30T08:30:00.000Z","firedAt":"2026-12-30T08:30:01.000Z","status":"failed","detail":"标签没打开","trigger":"schedule"}]"#
        let text = Self.json().replacingOccurrences(of: #","recentRuns":[]"#, with: run)
        let item = try schedule(text)
        XCTAssertEqual(TabScheduleText.lastResult(item, now: now, calendar: calendar), "上次 今天 16:30 失败 · 标签没打开")
        XCTAssertEqual(item.recentRuns.first?.failed, true)
    }

    func testStateTexts() throws {
        var item = try schedule()
        item.enabled = false
        XCTAssertEqual(TabScheduleText.state(item), "已暂停")
        item.closedAt = "2026-12-30T09:00:00.000Z"
        XCTAssertEqual(TabScheduleText.state(item), "标签已关闭，定时停着")
        item = try schedule()
        item.queuedFor = item.nextRunAt
        XCTAssertEqual(TabScheduleText.state(item), "排队中，标签空下来就发")
        item = try schedule()
        item.nextRunAt = nil
        XCTAssertEqual(TabScheduleText.state(item), "不会再运行")
    }

    func testTimestampsWithOffsetParse() {
        XCTAssertEqual(parseISO8601("2026-12-30T18:00:00+08:00"), parseISO8601("2026-12-30T10:00:00.000Z"))
        XCTAssertNotNil(parseISO8601("2026-12-30T10:00:00.123456+00:00"))
    }

    // MARK: 草稿 ↔ 请求

    func testCreateRequestCarriesTargetAndOmitsUnset() throws {
        var draft = TabScheduleDraft(now: now, calendar: calendar)
        draft.prompt = "  继续检查 CI \n"
        draft.kind = .workdays
        draft.times = ["14:00", "09:00", "14:00"]
        draft.windowOn = true
        draft.maxRuns = 5
        draft.overlap = .queue
        let target = TabScheduleTarget(computerId: "c", tabId: "tab-1", sessionId: "s-1", title: "修 bug", kind: .terminal,
                                       projectPath: "/x", cliTool: "claude")
        let expected: NSDictionary = [
            "tabId": "tab-1", "sessionId": "s-1", "tabTitle": "修 bug", "tabKind": "terminal", "projectPath": "/x",
            "cliTool": "claude", "prompt": "继续检查 CI",
            "rule": ["kind": "weekly", "days": [1, 2, 3, 4, 5], "times": ["09:00", "14:00"]] as NSDictionary,
            "options": ["window": ["start": "09:00", "end": "18:00"], "maxRuns": 5, "missed": "catch_up",
                        "overlap": "queue"] as NSDictionary,
        ]
        XCTAssertEqual(try object(draft.request(for: target)), expected)
    }

    func testUpdateRequestHasNoTargetOrEnabled() throws {
        var draft = TabScheduleDraft(now: now, calendar: calendar)
        draft.prompt = "x"
        draft.kind = .once
        draft.onceAt = "2027-01-02T08:30"
        draft.windowOn = true
        draft.maxRuns = 3
        let expected: NSDictionary = [
            "prompt": "x", "rule": ["kind": "once", "at": "2027-01-02T08:30"] as NSDictionary,
            "options": ["missed": "catch_up", "overlap": "skip"] as NSDictionary, // 一次性不带时间段 / 次数
        ]
        XCTAssertEqual(try object(draft.request(for: nil)), expected)
    }

    func testDraftRoundTripsEveryRule() throws {
        var item = try schedule()
        item.name = "巡检"
        item.options = TabScheduleOptions(window: .init(start: "22:00", end: "06:00"), startDate: "2026-12-31",
                                          endDate: "2027-01-31", maxRuns: 9, missed: .skip, overlap: .queue)
        let rules: [(TabScheduleRule, TabScheduleDraft.Kind)] = [
            (.interval(every: 45, unit: .minutes, days: [1, 5]), .interval), (.daily(times: ["08:00", "20:00"]), .daily),
            (.weekly(days: [1, 2, 3, 4, 5], times: ["09:00"]), .workdays), (.weekly(days: [0, 6], times: ["10:00"]), .weekly),
            (.monthly(day: 15, times: ["09:00"]), .monthly), (.cron(expr: "*/5 * * * *"), .cron),
        ]
        for (rule, kind) in rules {
            item.rule = rule
            let draft = TabScheduleDraft(item)
            XCTAssertEqual(draft.kind, kind)
            XCTAssertEqual(draft.rule, rule)
            XCTAssertEqual(draft.options, item.options, "没在手机上露出的 startDate 也要原样带回")
            XCTAssertEqual(draft.request(for: nil).name, "巡检")
        }
        // 没动过时间的一次性任务：带时区的原文不改写
        item.rule = .once(at: "2027-01-02T00:30:00.000Z")
        XCTAssertEqual(TabScheduleDraft(item).rule, item.rule)
    }

    func testWallClockIsNotShiftedByTimeZone() throws {
        let date = try XCTUnwrap(TabScheduleDraft.parseOnce("2027-01-02T08:30", calendar))
        XCTAssertEqual(TabScheduleDraft.wallClock(date, calendar), "2027-01-02T08:30")
        let day = try XCTUnwrap(TabScheduleDraft.parseDay("2027-01-31", calendar))
        XCTAssertEqual(TabScheduleDraft.day(day, calendar), "2027-01-31")
    }

    func testDraftValidation() {
        var draft = TabScheduleDraft(now: now, calendar: calendar)
        XCTAssertFalse(draft.canSave, "没写要发的话")
        XCTAssertEqual(draft.onceAt, "2026-12-31T09:00")
        draft.prompt = "x"
        XCTAssertTrue(draft.canSave)
        draft.kind = .weekly
        draft.weekdays = []
        XCTAssertFalse(draft.canSave)
        draft.kind = .cron
        draft.cron = "* * *"
        XCTAssertFalse(draft.canSave)
    }

    // MARK: 摘要

    func testSummaries() {
        let text = TabScheduleText.summary
        XCTAssertEqual(text(.interval(every: 30, unit: .minutes, days: [5, 1, 2, 3, 4]),
                            TabScheduleOptions(window: .init(start: "09:00", end: "18:00"))), "工作日 每 30 分钟 · 09:00–18:00")
        XCTAssertEqual(text(.interval(every: 2, unit: .hours, days: []), TabScheduleOptions()), "每 2 小时")
        XCTAssertEqual(text(.daily(times: ["14:00", "09:00"]), TabScheduleOptions()), "每天 09:00、14:00")
        XCTAssertEqual(text(.weekly(days: [6, 0], times: ["10:00"]), TabScheduleOptions()), "周末 10:00")
        XCTAssertEqual(text(.weekly(days: [3, 1], times: ["10:00"]), TabScheduleOptions(startDate: "2026-12-20")),
                       "周一、周三 10:00 · 从 2026-12-20 起")
        XCTAssertEqual(text(.monthly(day: 1, times: ["09:00"]), TabScheduleOptions(maxRuns: 3)), "每月 1 日 09:00 · 最多 3 次")
        XCTAssertEqual(text(.once(at: "2026-12-20T10:30"), TabScheduleOptions()), "仅一次 2026-12-20 10:30")
        XCTAssertEqual(text(.cron(expr: "*/5 * * * *"), TabScheduleOptions(endDate: "2027-01-31")),
                       "cron */5 * * * * · 至 2027-01-31")
    }

    // MARK: 目标匹配 / 结束提醒

    func testTargetMatching() throws {
        var item = try schedule()
        var target = TabScheduleTarget(computerId: "c", tabId: "tab-1", sessionId: "other", title: "", kind: .terminal)
        XCTAssertTrue(item.belongs(to: target), "会话换了，标签没换")
        target.tabId = "tab-2"
        target.sessionId = "s-1"
        XCTAssertFalse(item.belongs(to: target), "知道标签就只按标签认")
        target.tabId = nil
        XCTAssertTrue(item.belongs(to: target))
        item.paneId = "leaf-1"
        target.paneId = "leaf-2"
        XCTAssertFalse(item.belongs(to: target))
        XCTAssertTrue(target.isShell)
        target.cliTool = "codex"
        XCTAssertFalse(target.isShell)
    }

    func testMirrorTargetPrefersTabIdAndPane() throws {
        func leaf(_ id: String) -> TerminalNode { .leaf(TerminalLeaf(id: id, sessionId: "s-" + id, cliTool: "claude")) }
        let split = LayoutTab(id: "tab-split", title: "双屏", projectPath: "/x", terminalRootPane: .split([leaf("a"), leaf("b")]))
        let single = LayoutTab(id: "tab-one", title: "单屏", projectPath: "/x", terminalRootPane: leaf("c"))
        let chat = LayoutTab(id: "chat-1", title: "对话", contentType: "agent-chat", projectPath: "/x")
        let snapshot = LayoutSnapshot(layouts: [LayoutEntry(id: "L", name: "L",
                                                            rootPane: .panel(id: "p", activeTabId: nil, tabs: [split, single, chat]))])
        let running = ["s-a", "s-b", "s-c"].map { SessionInfo(sessionId: $0, status: "idle") }
        let cards = buildMirrorState(snapshot: snapshot, running: running, localLaunches: [:], now: now).groups.flatMap(\.cards)
        let targets = Dictionary(uniqueKeysWithValues: cards.map { ($0.sessionId, $0.scheduleTarget(computerId: "c")) })
        XCTAssertEqual(targets["s-b"]?.tabId, "tab-split")
        XCTAssertEqual(targets["s-b"]?.paneId, "b")
        XCTAssertEqual(targets["s-c"]?.tabId, "tab-one")
        XCTAssertNil(targets["s-c"]?.paneId)
        XCTAssertEqual(targets["chat-1"]?.tabId, "chat-1")
        XCTAssertEqual(targets["chat-1"]?.kind, .agentChat)
        XCTAssertNil(targets["chat-1"]?.sessionId)
    }

    func testEndWarningListsOnlyActive() throws {
        let active = try schedule()
        var paused = try schedule(Self.json(id: "ts-2"))
        paused.enabled = false
        paused.active = false
        XCTAssertEqual(TabScheduleText.endWarning("将终止「修 bug」。", schedules: [paused], effect: .tabCloses), "将终止「修 bug」。")
        let text = TabScheduleText.endWarning("将终止「修 bug」。", schedules: [active, paused], effect: .tabCloses)
        XCTAssertEqual(text, """
        将终止「修 bug」。

        这里还有 1 条定时任务，结束后都会停下：
        • 每 30 分钟：继续检查 CI
        在电脑上重新打开这个标签，它们会自动恢复。
        """)
    }

    func testEndWarningForSplitPaneAndUnknownTab() throws {
        var target = TabScheduleTarget(computerId: "c", tabId: "tab-1", sessionId: "s-1", title: "", kind: .terminal)
        XCTAssertEqual(target.endEffect, .tabCloses)
        target.paneId = "leaf-1"
        XCTAssertEqual(target.endEffect, .paneOnly)
        let pane = TabScheduleText.endWarning("x", schedules: [try schedule()], effect: target.endEffect)
        XCTAssertTrue(pane.contains("• 每 30 分钟：继续检查 CI"))
        XCTAssertTrue(pane.contains("定时不会停"))
        XCTAssertFalse(pane.contains("结束后都会停下"))
        target.paneId = nil
        target.tabId = nil
        XCTAssertEqual(target.endEffect, .unknown)
        let unknown = TabScheduleText.endWarning("x", schedules: [try schedule()], effect: target.endEffect)
        XCTAssertTrue(unknown.contains("如果标签也跟着关闭"))
        XCTAssertFalse(unknown.contains("结束后都会停下"))
    }

    func testBotAndLocalChatsHaveNoTarget() {
        XCTAssertNil(AcpChatSummary(chatId: "bot-1", engineId: "claude").scheduleTarget(computerId: "c"))
        XCTAssertEqual(AcpChatSummary(chatId: "chat-9", engineId: "claude").scheduleTarget(computerId: "c")?.tabId, "chat-9")
    }

    // MARK: 接口与模型

    @MainActor private func makeModel(_ respond: @escaping ScheduleStubProtocol.Handler) -> TabSchedulesModel {
        ScheduleStubProtocol.box.set(respond)
        return TabSchedulesModel(api: APIClient(baseURL: URL(string: "http://127.0.0.1:9")!, token: "t",
                                                protocolClasses: [ScheduleStubProtocol.self]))
    }

    private let target = TabScheduleTarget(computerId: "c", tabId: "tab-1", sessionId: "s-1", title: "修 bug", kind: .terminal)

    @MainActor func testOldComputerHidesFeatureWithoutError() async {
        let model = makeModel { _, _, _ in (404, "Not Found") }
        XCTAssertFalse(model.supported)
        await model.reload()
        XCTAssertEqual(model.support, .unsupported)
        XCTAssertNil(model.loadError)
        XCTAssertEqual(model.activeCount(for: target), 0)
    }

    @MainActor func testCodedNotFoundIsNotUnsupported() async {
        let model = makeModel { method, _, _ in
            method == "GET" ? (200, "[\(Self.json())]") : (404, #"{"code":"TAB_NOT_FOUND","message":"x"}"#)
        }
        await model.reload()
        XCTAssertTrue(model.supported)
        var draft = TabScheduleDraft()
        draft.prompt = "x"
        do {
            try await model.save(draft, id: nil, target: target)
            XCTFail("应当失败")
        } catch {
            XCTAssertEqual(error as? TabScheduleError, .tabNotFound)
        }
        XCTAssertTrue(model.supported)
        XCTAssertEqual(model.schedules.count, 1)
    }

    @MainActor func testReadOnlyHasReadableMessage() async {
        let model = makeModel { method, _, _ in
            method == "GET" ? (200, "[\(Self.json())]")
                : (403, #"{"code":"READ_ONLY","message":"Remote read-only mode is enabled; write operations are not allowed"}"#)
        }
        await model.reload()
        do {
            try await model.setEnabled("ts-1", false)
            XCTFail("应当失败")
        } catch {
            XCTAssertEqual(error as? TabScheduleError, .readOnly)
            XCTAssertTrue(error.localizedDescription.contains("远程只读"))
        }
    }

    @MainActor func testBadScheduleShowsServerMessage() async {
        let model = makeModel { _, _, _ in (400, #"{"code":"TAB_SCHEDULE_LIMIT","message":"一个标签最多 20 条"}"#) }
        do {
            try await model.runNow("ts-1")
            XCTFail("应当失败")
        } catch {
            XCTAssertEqual(error.localizedDescription, "一个标签最多 20 条")
        }
    }

    @MainActor func testWritesHitContractRoutesAndUpdateList() async throws {
        let log = RequestLog()
        let model = makeModel { method, path, body in
            log.add("\(method) \(path) \(body)")
            switch (method, path) {
            case ("GET", _): return (200, "[]")
            case ("DELETE", _): return (200, #"{"ok":true}"#)
            case ("POST", "/api/tab-schedules/preview"):
                return (200, #"{"summary":"每 30 分钟","next":["2026-12-30T10:00:00.000Z","bad"]}"#)
            default: return (200, Self.json())
            }
        }
        var draft = TabScheduleDraft()
        draft.prompt = "继续检查 CI"
        let preview = try await model.preview(draft)
        XCTAssertEqual(preview.dates.count, 1)
        try await model.save(draft, id: nil, target: target)
        XCTAssertEqual(model.activeCount(for: target), 1)
        try await model.save(draft, id: "ts-1", target: target)
        try await model.setEnabled("ts-1", false)
        try await model.runNow("ts-1")
        XCTAssertEqual(model.schedules.count, 1)
        try await model.delete("ts-1")
        XCTAssertTrue(model.schedules.isEmpty)
        let routes = log.entries.map { $0.split(separator: " ").prefix(2).joined(separator: " ") }
        XCTAssertEqual(routes, ["POST /api/tab-schedules/preview", "POST /api/tab-schedules", "PUT /api/tab-schedules/ts-1",
                                "POST /api/tab-schedules/ts-1/enabled", "POST /api/tab-schedules/ts-1/run",
                                "DELETE /api/tab-schedules/ts-1"])
        XCTAssertTrue(log.entries[3].hasSuffix(#"{"enabled":false}"#))
    }

    // MARK: 演示

    func testDemoServerSupportsSchedules() async throws {
        let server = DemoServer(terminals: DemoTerminalStore())
        func call<T: Decodable>(_ type: T.Type, _ method: String, _ path: String, _ body: (any Encodable)? = nil) throws -> T {
            let response = server.handle(method: method, path: "/api/tab-schedules" + path,
                                         body: try body.map { try JSONEncoder().encode($0) }, now: now)
            XCTAssertEqual(response.status, 200, "\(method) \(path)")
            return try JSONDecoder().decode(T.self, from: response.body)
        }
        let seeded = try call([TabSchedule].self, "GET", "")
        XCTAssertEqual(seeded.filter { $0.tabId == "t-api" && $0.active }.count, 1)
        var draft = TabScheduleDraft(now: now)
        draft.prompt = "npm test"
        let made = try call(TabSchedule.self, "POST", "", draft.request(for: TabScheduleTarget(
            computerId: "demo", tabId: nil, sessionId: "d-shell", title: "Terminal", kind: .terminal)))
        XCTAssertEqual(made.tabId, "t-shell", "只有会话 id 时按会话找标签")
        XCTAssertTrue(made.active)
        XCTAssertNotNil(try call(TabSchedule.self, "POST", "/\(made.id)/run").runRequestedAt)
        XCTAssertEqual(try call([TabSchedule].self, "GET", "").first { $0.id == made.id }?.recentRuns.first?.status, "sent")
        XCTAssertFalse(try call(TabSchedule.self, "POST", "/\(made.id)/enabled", ["enabled": false]).active)
        // 关掉会话：定时停着但还在
        _ = server.handle(method: "DELETE", path: "/api/sessions/d-api", now: now)
        let closed = try call([TabSchedule].self, "GET", "").filter { $0.tabId == "t-api" }
        XCTAssertEqual(closed.count, 2)
        XCTAssertTrue(closed.allSatisfy { $0.closedAt != nil && !$0.active })
        XCTAssertEqual(server.handle(method: "DELETE", path: "/api/tab-schedules/nope", now: now).status, 404)
    }

    func testDemoClock() {
        let clock = { (rule: TabScheduleRule, options: TabScheduleOptions) in
            DemoScheduleClock.next(rule, options, after: self.now, count: 3, calendar: self.calendar)
                .map { TabScheduleDraft.wallClock($0, self.calendar) }
        }
        XCTAssertEqual(clock(.interval(every: 30, unit: .minutes, days: []), TabScheduleOptions(window: .init(start: "09:00", end: "18:00"))),
                       ["2026-12-30T17:30", "2026-12-30T18:00", "2026-12-31T09:00"])
        XCTAssertEqual(clock(.cron(expr: "0 9 * * 1-5"), TabScheduleOptions()),
                       ["2026-12-31T09:00", "2027-01-01T09:00", "2027-01-04T09:00"])
        XCTAssertEqual(clock(.once(at: "2020-01-01T00:00"), TabScheduleOptions()), [])
    }
}

private final class RequestLog: @unchecked Sendable {
    private let lock = NSLock()
    private var lines: [String] = []
    var entries: [String] { lock.withLock { lines } }
    func add(_ line: String) { lock.withLock { lines.append(line) } }
}

final class ScheduleStubProtocol: URLProtocol, @unchecked Sendable {
    typealias Handler = @Sendable (_ method: String, _ path: String, _ body: String) -> (Int, String)

    final class Box: @unchecked Sendable {
        private let lock = NSLock()
        private var handler: Handler?
        func set(_ next: @escaping Handler) { lock.withLock { handler = next } }
        func get() -> Handler? { lock.withLock { handler } }
    }
    static let box = Box()

    override class func canInit(with request: URLRequest) -> Bool { true }
    override class func canonicalRequest(for request: URLRequest) -> URLRequest { request }
    override func startLoading() {
        var body = Data()
        if let stream = request.httpBodyStream {
            stream.open()
            var buffer = [UInt8](repeating: 0, count: 4096)
            while case let count = stream.read(&buffer, maxLength: buffer.count), count > 0 { body.append(buffer, count: count) }
            stream.close()
        }
        let (status, text) = Self.box.get()?(request.httpMethod ?? "GET", request.url!.path(), String(decoding: body, as: UTF8.self)) ?? (500, "")
        let response = HTTPURLResponse(url: request.url!, statusCode: status, httpVersion: "HTTP/1.1", headerFields: nil)!
        client?.urlProtocol(self, didReceive: response, cacheStoragePolicy: .notAllowed)
        client?.urlProtocol(self, didLoad: Data(text.utf8))
        client?.urlProtocolDidFinishLoading(self)
    }
    override func stopLoading() {}
}
