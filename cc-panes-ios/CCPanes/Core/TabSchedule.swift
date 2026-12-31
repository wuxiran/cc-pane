import Foundation

// 标签定时任务（docs/127）：给电脑上某个终端标签 / Agent 对话标签挂定时，到点把一句话发进去。
// 这里是契约模型、目标匹配与人话摘要；接口在 `APIClient+TabSchedules.swift`，编辑草稿在 `TabScheduleDraft.swift`。

/// 规则（时间一律是电脑的本地时间，星期 0 = 周日 … 6 = 周六）。
enum TabScheduleRule: Codable, Equatable, Sendable {
    enum Unit: String, Codable, Sendable, CaseIterable { case minutes, hours }

    case interval(every: Int, unit: Unit, days: [Int])
    case daily(times: [String])
    case weekly(days: [Int], times: [String])
    case monthly(day: Int, times: [String])
    /// `YYYY-MM-DDTHH:MM`（电脑本地时间）或 RFC 3339。
    case once(at: String)
    /// 5 字段 cron。
    case cron(expr: String)
    /// 比手机新的电脑端才有的规则：照样列出（摘要用电脑端给的），但不能在手机上改。
    case unknown(kind: String)

    private enum CodingKeys: String, CodingKey { case kind, every, unit, days, times, day, at, expr }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        let kind = try c.decode(String.self, forKey: .kind)
        let days = { (try c.decodeIfPresent([Int].self, forKey: .days)) ?? [] }
        let times = { (try c.decodeIfPresent([String].self, forKey: .times)) ?? [] }
        switch kind {
        case "interval":
            self = .interval(every: try c.decode(Int.self, forKey: .every), unit: try c.decode(Unit.self, forKey: .unit),
                             days: try days())
        case "daily": self = .daily(times: try times())
        case "weekly": self = .weekly(days: try days(), times: try times())
        case "monthly": self = .monthly(day: try c.decode(Int.self, forKey: .day), times: try times())
        case "once": self = .once(at: try c.decode(String.self, forKey: .at))
        case "cron": self = .cron(expr: try c.decode(String.self, forKey: .expr))
        default: self = .unknown(kind: kind)
        }
    }

    func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: CodingKeys.self)
        switch self {
        case .interval(let every, let unit, let days):
            try c.encode("interval", forKey: .kind)
            try c.encode(every, forKey: .every)
            try c.encode(unit, forKey: .unit)
            try c.encode(days, forKey: .days)
        case .daily(let times):
            try c.encode("daily", forKey: .kind)
            try c.encode(times, forKey: .times)
        case .weekly(let days, let times):
            try c.encode("weekly", forKey: .kind)
            try c.encode(days, forKey: .days)
            try c.encode(times, forKey: .times)
        case .monthly(let day, let times):
            try c.encode("monthly", forKey: .kind)
            try c.encode(day, forKey: .day)
            try c.encode(times, forKey: .times)
        case .once(let at):
            try c.encode("once", forKey: .kind)
            try c.encode(at, forKey: .at)
        case .cron(let expr):
            try c.encode("cron", forKey: .kind)
            try c.encode(expr, forKey: .expr)
        case .unknown(let kind):
            try c.encode(kind, forKey: .kind)
        }
    }

    var isEditable: Bool { if case .unknown = self { false } else { true } }
}

struct TabScheduleOptions: Codable, Equatable, Sendable {
    struct Window: Codable, Equatable, Sendable {
        var start: String
        var end: String
    }

    /// 到点时电脑睡着 / 应用没开：补一次，或跳过。
    enum Missed: String, Codable, CaseIterable, Sendable { case catchUp = "catch_up", skip }
    /// 到点时标签在忙：跳过，或闲下来再发（只排一次）。
    enum Overlap: String, Codable, CaseIterable, Sendable { case skip, queue }

    var window: Window?
    var startDate: String?
    var endDate: String?
    var maxRuns: Int?
    var missed: Missed = .catchUp
    var overlap: Overlap = .skip

    init(window: Window? = nil, startDate: String? = nil, endDate: String? = nil, maxRuns: Int? = nil,
         missed: Missed = .catchUp, overlap: Overlap = .skip) {
        self.window = window
        self.startDate = startDate
        self.endDate = endDate
        self.maxRuns = maxRuns
        self.missed = missed
        self.overlap = overlap
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        window = try c.decodeIfPresent(Window.self, forKey: .window)
        startDate = nonEmpty(try c.decodeIfPresent(String.self, forKey: .startDate))
        endDate = nonEmpty(try c.decodeIfPresent(String.self, forKey: .endDate))
        maxRuns = try c.decodeIfPresent(Int.self, forKey: .maxRuns)
        missed = (try? c.decodeIfPresent(Missed.self, forKey: .missed)) ?? .catchUp
        overlap = (try? c.decodeIfPresent(Overlap.self, forKey: .overlap)) ?? .skip
    }
}

/// 一次触发的记录。
struct TabScheduleRun: Codable, Identifiable, Equatable, Sendable {
    var id: String
    var scheduleId: String?
    var tabId: String?
    var scheduledFor: String?
    var firedAt: String?
    /// pending / sent / queued / skipped_busy / missed / failed
    var status: String
    var sessionId: String?
    var detail: String?
    /// schedule / catch_up / manual
    var trigger: String?

    var date: Date? { (firedAt ?? scheduledFor).flatMap(parseISO8601) }

    var statusLabel: String {
        switch status {
        case "pending": "正在执行"
        case "sent": "已发送"
        case "queued": "排队中"
        case "skipped_busy": "在忙，已跳过"
        case "missed": "已错过"
        case "failed": "失败"
        default: status
        }
    }

    var failed: Bool { status == "failed" || status == "missed" }

    var triggerLabel: String? {
        switch trigger {
        case "manual": "手动"
        case "catch_up": "补跑"
        default: nil
        }
    }
}

enum TabScheduleKind: String, Codable, Sendable { case terminal, agentChat }

/// GET /api/tab-schedules 元素。
struct TabSchedule: Codable, Identifiable, Equatable, Sendable {
    var id: String
    var tabId: String
    var tabTitle: String?
    var tabKind: TabScheduleKind
    var paneId: String?
    var sessionId: String?
    var projectPath: String?
    var cliTool: String?
    var name: String?
    var prompt: String
    var rule: TabScheduleRule
    var options: TabScheduleOptions
    var enabled: Bool
    var nextRunAt: String?
    var queuedFor: String?
    var runRequestedAt: String?
    var lastRunAt: String?
    var runCount: Int
    var closedAt: String?
    var createdBy: String?
    var createdAt: String?
    var updatedAt: String?
    /// 还会触发（关标签时要提醒的就是这些）。
    var active: Bool
    /// 电脑端给的中文摘要；认得的规则一律用手机自己的 `summaryText`。
    var summary: String?
    var recentRuns: [TabScheduleRun]

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decode(String.self, forKey: .id)
        tabId = try c.decode(String.self, forKey: .tabId)
        tabTitle = try c.decodeIfPresent(String.self, forKey: .tabTitle)
        tabKind = (try? c.decodeIfPresent(TabScheduleKind.self, forKey: .tabKind)) ?? .terminal
        paneId = nonEmpty(try c.decodeIfPresent(String.self, forKey: .paneId))
        sessionId = nonEmpty(try c.decodeIfPresent(String.self, forKey: .sessionId))
        projectPath = try c.decodeIfPresent(String.self, forKey: .projectPath)
        cliTool = try c.decodeIfPresent(String.self, forKey: .cliTool)
        name = nonEmpty(try c.decodeIfPresent(String.self, forKey: .name))
        prompt = try c.decode(String.self, forKey: .prompt)
        rule = try c.decode(TabScheduleRule.self, forKey: .rule)
        options = try c.decodeIfPresent(TabScheduleOptions.self, forKey: .options) ?? TabScheduleOptions()
        enabled = try c.decodeIfPresent(Bool.self, forKey: .enabled) ?? true
        nextRunAt = nonEmpty(try c.decodeIfPresent(String.self, forKey: .nextRunAt))
        queuedFor = nonEmpty(try c.decodeIfPresent(String.self, forKey: .queuedFor))
        runRequestedAt = nonEmpty(try c.decodeIfPresent(String.self, forKey: .runRequestedAt))
        lastRunAt = nonEmpty(try c.decodeIfPresent(String.self, forKey: .lastRunAt))
        runCount = try c.decodeIfPresent(Int.self, forKey: .runCount) ?? 0
        closedAt = nonEmpty(try c.decodeIfPresent(String.self, forKey: .closedAt))
        createdBy = try c.decodeIfPresent(String.self, forKey: .createdBy)
        createdAt = try c.decodeIfPresent(String.self, forKey: .createdAt)
        updatedAt = try c.decodeIfPresent(String.self, forKey: .updatedAt)
        active = try c.decodeIfPresent(Bool.self, forKey: .active)
            ?? (enabled && closedAt == nil && (nextRunAt != nil || queuedFor != nil || runRequestedAt != nil))
        summary = nonEmpty(try c.decodeIfPresent(String.self, forKey: .summary))
        recentRuns = (try? c.decodeIfPresent(LossyArray<TabScheduleRun>.self, forKey: .recentRuns))?.items ?? []
    }

    /// 列表标题：名字优先，否则是要发的话（压成一行）。
    var title: String {
        name ?? prompt.split(whereSeparator: \.isNewline).joined(separator: " ")
    }

    var summaryText: String {
        rule.isEditable ? TabScheduleText.summary(rule, options) : (summary ?? "自定义规则")
    }

    /// 这条定时挂在 `target` 上。知道标签 id 时只按标签认；分屏标签里明确指定了别的格的不算。
    func belongs(to target: TabScheduleTarget) -> Bool {
        if let paneId, let other = target.paneId, paneId != other { return false }
        if let tab = target.tabId { return tabId == tab }
        return target.sessionId != nil && sessionId == target.sessionId
    }
}

/// 要挂定时的那个标签。布局镜像里认得就带 `tabId`（对话标签 = chatId），否则只有会话 id，由电脑端去找标签。
struct TabScheduleTarget: Identifiable, Hashable, Sendable {
    var computerId: String
    var tabId: String?
    var sessionId: String?
    var paneId: String? = nil
    var title: String
    var kind: TabScheduleKind
    var projectPath: String? = nil
    var cliTool: String? = nil

    var id: String { [computerId, tabId ?? "", sessionId ?? "", paneId ?? ""].joined(separator: "|") }

    /// 从手机结束这个会话 / 对话，对标签上的定时意味着什么（整个标签关掉才会停，docs/127 §1）。
    enum EndEffect: Hashable, Sendable {
        /// 标签跟着关，定时停下。
        case tabCloses
        /// 只结束分屏标签里的一格，标签还在，定时不停。
        case paneOnly
        /// 不知道它在哪个标签里。
        case unknown
    }

    var endEffect: EndEffect {
        if paneId != nil { return .paneOnly }
        return tabId == nil ? .unknown : .tabCloses
    }

    /// 普通 shell：到点就是执行这条命令。
    var isShell: Bool {
        guard kind == .terminal else { return false }
        return nonEmpty(cliTool).map { $0 == "none" || $0 == "shell" } ?? true
    }
}

extension MirrorCard {
    func scheduleTarget(computerId: String) -> TabScheduleTarget {
        TabScheduleTarget(computerId: computerId, tabId: chat?.chatId ?? nonEmpty(tab?.tabId),
                          sessionId: isAgentChat ? nil : sessionId, paneId: tab?.paneId, title: displayTitle,
                          kind: isAgentChat ? .agentChat : .terminal, projectPath: nonEmpty(projectPath),
                          cliTool: nonEmpty(cliTool))
    }
}

/// 新建 / 修改的请求体。修改时不带目标标签（电脑端也不看），不带 `enabled` = 保持原样。
struct SetTabScheduleRequest: Codable, Equatable, Sendable {
    var tabId: String?
    var sessionId: String?
    var tabTitle: String?
    var tabKind: TabScheduleKind?
    var paneId: String?
    var projectPath: String?
    var cliTool: String?
    var name: String?
    var prompt: String
    var rule: TabScheduleRule
    var options: TabScheduleOptions?
    var enabled: Bool?
}

/// 界面文案（纯函数）。口径与桌面 `web/lib/workbench/scheduleRules.ts` 一致。
enum TabScheduleText {
    static let workdays = [1, 2, 3, 4, 5]

    static func days(_ days: [Int]) -> String? {
        let unique = Set(days).filter { (0...6).contains($0) }.sorted()
        if unique.isEmpty || unique.count == 7 { return nil }
        if unique == workdays { return "工作日" }
        if unique == [0, 6] { return "周末" }
        return unique.map { AutomationSchedule.weekdayLabels[$0] }.joined(separator: "、")
    }

    static func times(_ times: [String]) -> String { Set(times).sorted().joined(separator: "、") }

    static func rule(_ rule: TabScheduleRule) -> String {
        switch rule {
        case .interval(let every, let unit, let on):
            [days(on), "每 \(every) \(unit == .hours ? "小时" : "分钟")"].compactMap { $0 }.joined(separator: " ")
        case .daily(let at): "每天 \(times(at))"
        case .weekly(let on, let at): "\(days(on) ?? "每天") \(times(at))"
        case .monthly(let day, let at): "每月 \(day) 日 \(times(at))"
        case .once(let at): "仅一次 \(at.prefix(16).replacingOccurrences(of: "T", with: " "))"
        case .cron(let expr): "cron \(expr.trimmingCharacters(in: .whitespaces))"
        case .unknown: "自定义规则"
        }
    }

    /// 「工作日 每 30 分钟 · 09:00–18:00 · 最多 3 次」。
    static func summary(_ rule: TabScheduleRule, _ options: TabScheduleOptions) -> String {
        var parts = [self.rule(rule)]
        if let window = options.window { parts.append("\(window.start)–\(window.end)") }
        switch (options.startDate, options.endDate) {
        case let (start?, end?): parts.append("\(start) 至 \(end)")
        case let (start?, nil): parts.append("从 \(start) 起")
        case let (nil, end?): parts.append("至 \(end)")
        case (nil, nil): break
        }
        if let max = options.maxRuns { parts.append("最多 \(max) 次") }
        return parts.joined(separator: " · ")
    }

    /// 时刻（换算到手机的时区）：「今天 10:30」「明天 09:00」「12月31日 周四 09:00」。
    static func time(_ date: Date, now: Date = .now, calendar: Calendar = .current) -> String {
        AutomationSchedule.describeNextRun(Int64(date.timeIntervalSince1970 * 1000), now: now, calendar: calendar)
    }

    /// 列表第二行：现在是什么状态、下次什么时候。
    static func state(_ schedule: TabSchedule, now: Date = .now, calendar: Calendar = .current) -> String {
        if schedule.closedAt != nil { return "标签已关闭，定时停着" }
        if schedule.runRequestedAt != nil { return "即将运行" }
        if !schedule.enabled { return "已暂停" }
        if schedule.queuedFor != nil { return "排队中，标签空下来就发" }
        if let next = schedule.nextRunAt.flatMap(parseISO8601) { return "下次 " + time(next, now: now, calendar: calendar) }
        return "不会再运行"
    }

    static func lastResult(_ schedule: TabSchedule, now: Date = .now, calendar: Calendar = .current) -> String? {
        guard let run = schedule.recentRuns.first else { return nil }
        let when = run.date.map { time($0, now: now, calendar: calendar) }
        return (["上次", when, run.statusLabel].compactMap { $0 } + [nonEmpty(run.detail)].compactMap { $0 }.map { "· " + $0 })
            .joined(separator: " ")
    }

    /// 结束会话 / 对话前的说明：原来的话 + 还会触发的定时逐条列出，并说清它们会不会停。没有就只有原来的话。
    static func endWarning(_ base: String, schedules: [TabSchedule], effect: TabScheduleTarget.EndEffect) -> String {
        let active = schedules.filter(\.active)
        guard !active.isEmpty else { return base }
        let lines = active.map { "• \($0.summaryText)：\(clip($0.title))" }
        let count = "\(active.count) 条定时任务"
        let (head, tail) = switch effect {
        case .tabCloses: ("这里还有 \(count)，结束后都会停下：", "在电脑上重新打开这个标签，它们会自动恢复。")
        case .paneOnly: ("这里还有 \(count)：", "这次只结束分屏里的一格，定时不会停；关掉整个标签才会停下。")
        case .unknown: ("这里还有 \(count)：", "如果标签也跟着关闭，它们会停下；在电脑上重新打开后自动恢复。")
        }
        return ([base, "", head] + lines + [tail]).joined(separator: "\n")
    }

    static func clip(_ text: String, _ limit: Int = 40) -> String {
        text.count > limit ? text.prefix(limit) + "…" : text
    }
}
