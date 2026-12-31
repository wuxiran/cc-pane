import Foundation

/// 演示电脑的标签定时任务（docs/127 的接口子集）：增删改查与预览都能用，「立即运行」只留一条假记录，不会真的发送。
/// 调用方（`DemoServer`）负责加锁。
struct DemoSchedules {
    private var items: [TabSchedule] = []
    private var seeded = false
    private var counter = 0

    mutating func handle(method: String, parts: [String], query: [String: String], body: Data?, now: Date,
                         tabOf: (String) -> String?) -> DemoServer.Response {
        seed(now)
        switch (method, parts.count, parts.last ?? "") {
        case ("GET", 0, _):
            flushRequested(now)
            return Self.encode(items.filter { item in
                (query["tabId"].map { $0 == item.tabId } ?? true) && (query["sessionId"].map { $0 == item.sessionId } ?? true)
            })
        case ("POST", 0, _): return create(body, now: now, tabOf: tabOf)
        case ("POST", 1, "preview"):
            struct Body: Decodable { var rule: TabScheduleRule; var options: TabScheduleOptions?; var count: Int? }
            guard let body = Self.decode(Body.self, body) else { return Self.invalid() }
            let options = body.options ?? TabScheduleOptions()
            let next = DemoScheduleClock.next(body.rule, options, after: now, count: body.count ?? 3)
            return Self.encode(TabSchedulePreview(summary: TabScheduleText.summary(body.rule, options), next: next.map(Self.iso)))
        default: break
        }
        guard let id = parts.first, let index = items.firstIndex(where: { $0.id == id }) else {
            return Self.error(404, "TAB_SCHEDULE_NOT_FOUND", "这条定时任务不存在")
        }
        switch (method, parts.count, parts.last ?? "") {
        case ("PUT", 1, _):
            guard let request = Self.decode(SetTabScheduleRequest.self, body) else { return Self.invalid() }
            items[index].name = request.name
            items[index].prompt = request.prompt
            items[index].rule = request.rule
            items[index].options = request.options ?? TabScheduleOptions()
            if let enabled = request.enabled { items[index].enabled = enabled }
        case ("POST", 2, "enabled"):
            guard let flag = Self.decode([String: Bool].self, body)?["enabled"] else { return Self.invalid() }
            items[index].enabled = flag
        case ("POST", 2, "run"):
            items[index].runRequestedAt = Self.iso(now)
            return Self.encode(items[index])
        case ("GET", 2, "runs"): return Self.encode(items[index].recentRuns)
        case ("DELETE", 1, _):
            items.remove(at: index)
            return .json(["ok": true])
        default: return .notFound()
        }
        refresh(index, now: now)
        return Self.encode(items[index])
    }

    /// 会话在演示里被关掉：它的定时停下、标成已关闭。
    mutating func sessionClosed(_ sessionId: String, now: Date) {
        seed(now)
        for index in items.indices where items[index].sessionId == sessionId {
            items[index].closedAt = Self.iso(now)
            refresh(index, now: now)
        }
    }

    private mutating func create(_ body: Data?, now: Date, tabOf: (String) -> String?) -> DemoServer.Response {
        guard let request = Self.decode(SetTabScheduleRequest.self, body) else { return Self.invalid() }
        guard let tab = request.tabId ?? request.sessionId.flatMap(tabOf) else {
            return Self.error(404, "TAB_NOT_FOUND", "找不到这个会话的标签")
        }
        counter += 1
        guard let made = Self.make("ts-demo-new-\(counter)", tab: tab, request, now: now) else { return Self.invalid() }
        guard made.nextRunAt != nil else { return Self.error(400, "TAB_SCHEDULE_NEVER_FIRES", "按这个规则不会再触发，请检查时间") }
        items.append(made)
        return Self.encode(made)
    }

    private mutating func refresh(_ index: Int, now: Date) {
        let item = items[index]
        items[index].nextRunAt = item.enabled
            ? DemoScheduleClock.next(item.rule, item.options, after: now, count: 1).first.map(Self.iso) : nil
        items[index].active = item.enabled && item.closedAt == nil && items[index].nextRunAt != nil
        items[index].summary = TabScheduleText.summary(item.rule, item.options)
    }

    private mutating func flushRequested(_ now: Date) {
        for index in items.indices where items[index].runRequestedAt != nil {
            counter += 1
            items[index].runRequestedAt = nil
            items[index].lastRunAt = Self.iso(now)
            items[index].runCount += 1
            items[index].recentRuns.insert(Self.run("run-\(counter)", items[index], now, status: "sent", trigger: "manual"), at: 0)
        }
    }

    private mutating func seed(_ now: Date) {
        guard !seeded else { return }
        seeded = true
        func add(_ id: String, _ session: DemoCatalog.Session, _ prompt: String, _ rule: TabScheduleRule,
                 _ options: TabScheduleOptions = TabScheduleOptions(), enabled: Bool = true, ran: [(TimeInterval, String)] = []) {
            let request = SetTabScheduleRequest(sessionId: session.id, tabTitle: session.title, tabKind: .terminal,
                                                projectPath: DemoCatalog.path(session.project), cliTool: session.cliTool,
                                                prompt: prompt, rule: rule, options: options, enabled: enabled)
            guard var item = Self.make(id, tab: session.tabId, request, now: now) else { return }
            item.recentRuns = ran.enumerated().map { index, entry in
                Self.run("\(id)-run-\(index)", item, now.addingTimeInterval(-entry.0), status: entry.1, trigger: "schedule")
            }
            item.runCount = ran.filter { $0.1 == "sent" }.count
            items.append(item)
        }
        if let api = DemoCatalog.session("d-api") {
            add("ts-demo-ci", api, "看一眼 CI，失败的话说明原因", .interval(every: 30, unit: .minutes, days: TabScheduleText.workdays),
                TabScheduleOptions(window: .init(start: "09:00", end: "18:00"), overlap: .queue),
                ran: [(1_500, "sent"), (3_300, "skipped_busy"), (5_100, "sent")])
            add("ts-demo-report", api, "把今天的改动写成一段日报", .weekly(days: [5], times: ["17:30"]), enabled: false)
        }
        if let shell = DemoCatalog.session("d-shell") {
            add("ts-demo-test", shell, "npm test", .daily(times: ["08:30"]), ran: [(36_000, "sent")])
        }
    }

    // MARK: 工具

    /// 走一遍 JSON：`TabSchedule` 只有解码构造器，字段缺省口径也与真电脑一致。
    private static func make(_ id: String, tab: String, _ request: SetTabScheduleRequest, now: Date) -> TabSchedule? {
        guard var object = (try? JSONSerialization.jsonObject(with: encode(request).body)) as? [String: Any] else { return nil }
        let options = request.options ?? TabScheduleOptions()
        let enabled = request.enabled ?? true
        object["id"] = id
        object["tabId"] = tab
        object["enabled"] = enabled
        object["createdBy"] = "phone"
        object["createdAt"] = iso(now)
        object["updatedAt"] = iso(now)
        object["summary"] = TabScheduleText.summary(request.rule, options)
        if enabled, let next = DemoScheduleClock.next(request.rule, options, after: now, count: 1).first {
            object["nextRunAt"] = iso(next)
        }
        return decode(TabSchedule.self, try? JSONSerialization.data(withJSONObject: object))
    }

    private static func run(_ id: String, _ item: TabSchedule, _ date: Date, status: String, trigger: String) -> TabScheduleRun {
        TabScheduleRun(id: id, scheduleId: item.id, tabId: item.tabId, scheduledFor: iso(date), firedAt: iso(date),
                       status: status, sessionId: item.sessionId, trigger: trigger)
    }

    private static func iso(_ date: Date) -> String { date.formatted(Date.ISO8601FormatStyle(includingFractionalSeconds: true)) }
    private static func decode<T: Decodable>(_ type: T.Type, _ data: Data?) -> T? { data.flatMap { try? JSONDecoder().decode(type, from: $0) } }
    private static func encode(_ value: some Encodable) -> DemoServer.Response {
        DemoServer.Response(status: 200, body: (try? JSONEncoder().encode(value)) ?? Data("null".utf8))
    }
    private static func error(_ status: Int, _ code: String, _ message: String) -> DemoServer.Response {
        .json(["code": code, "message": message], status: status)
    }
    private static func invalid() -> DemoServer.Response { error(400, "TAB_SCHEDULE_INVALID", "定时任务的内容不对") }
}

/// 演示用的「接下来几次」：真电脑由电脑端算，这里只求样例说得通。
enum DemoScheduleClock {
    static func next(_ rule: TabScheduleRule, _ options: TabScheduleOptions, after: Date, count: Int,
                     calendar: Calendar = .current) -> [Date] {
        if case .once(let at) = rule {
            return TabScheduleDraft.parseOnce(at, calendar).map { $0 > after ? [$0] : [] } ?? []
        }
        guard count > 0, let plan = plan(rule, options) else { return [] }
        var found: [Date] = []
        var day = calendar.startOfDay(for: after)
        for _ in 0..<800 {
            let text = TabScheduleDraft.day(day, calendar)
            if let end = options.endDate, text > end { break }
            if text >= options.startDate ?? "", plan.day(calendar.dateComponents([.day, .month, .weekday], from: day)) {
                for minute in plan.minutes where inWindow(minute, options.window) {
                    guard let date = calendar.date(bySettingHour: minute / 60, minute: minute % 60, second: 0, of: day),
                          date > after else { continue }
                    found.append(date)
                    if found.count == min(count, options.maxRuns ?? count) { return found }
                }
            }
            guard let tomorrow = calendar.date(byAdding: .day, value: 1, to: day) else { break }
            day = tomorrow
        }
        return found
    }

    private struct Plan {
        var minutes: [Int]
        var day: (DateComponents) -> Bool
    }

    private static func plan(_ rule: TabScheduleRule, _ options: TabScheduleOptions) -> Plan? {
        let on = { (days: [Int]) in { (c: DateComponents) in days.isEmpty || days.contains((c.weekday ?? 1) - 1) } }
        let at = { (times: [String]) in times.compactMap(minutes).sorted() }
        switch rule {
        case .interval(let every, let unit, let days):
            let step = max(1, every) * (unit == .hours ? 60 : 1)
            let start = options.window.flatMap { minutes($0.start) } ?? 0
            return Plan(minutes: Array(stride(from: start, to: 1440, by: step)), day: on(days))
        case .daily(let times): return Plan(minutes: at(times), day: { _ in true })
        case .weekly(let days, let times): return Plan(minutes: at(times), day: on(days))
        case .monthly(let day, let times): return Plan(minutes: at(times), day: { $0.day == day })
        case .cron(let expr):
            let fields = expr.split(whereSeparator: \.isWhitespace).map(String.init)
            guard fields.count == 5, let minute = values(fields[0], 0...59), let hour = values(fields[1], 0...23),
                  let day = values(fields[2], 1...31), let month = values(fields[3], 1...12),
                  let weekday = values(fields[4], 0...7) else { return nil }
            return Plan(minutes: hour.sorted().flatMap { h in minute.sorted().map { h * 60 + $0 } }, day: { c in
                let w = (c.weekday ?? 1) - 1
                return day.contains(c.day ?? 0) && month.contains(c.month ?? 0) && (weekday.contains(w) || (w == 0 && weekday.contains(7)))
            })
        case .once, .unknown: return nil
        }
    }

    private static func minutes(_ time: String) -> Int? {
        let parts = time.split(separator: ":").compactMap { Int($0) }
        return parts.count == 2 ? parts[0] * 60 + parts[1] : nil
    }

    private static func inWindow(_ minute: Int, _ window: TabScheduleOptions.Window?) -> Bool {
        guard let window, let start = minutes(window.start), let end = minutes(window.end) else { return true }
        return start <= end ? (start...end).contains(minute) : minute >= start || minute <= end
    }

    /// cron 一个字段：`*`、`*/n`、`a-b`、`a-b/n`、逗号列表。
    private static func values(_ field: String, _ range: ClosedRange<Int>) -> Set<Int>? {
        var out = Set<Int>()
        for item in field.split(separator: ",") {
            let halves = item.split(separator: "/").map(String.init)
            guard let head = halves.first, halves.count <= 2 else { return nil }
            let step = halves.count == 2 ? Int(halves[1]) ?? 0 : 1
            guard step > 0 else { return nil }
            var span = range
            if head != "*" {
                let ends = head.split(separator: "-").compactMap { Int($0) }
                guard let low = ends.first, let high = ends.last, ends.count <= 2, low <= high,
                      range.contains(low), range.contains(high) else { return nil }
                span = low...high
            }
            out.formUnion(stride(from: span.lowerBound, through: span.upperBound, by: step))
        }
        return out.isEmpty ? nil : out
    }
}
