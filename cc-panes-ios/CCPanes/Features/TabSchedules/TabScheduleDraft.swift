import Foundation

/// 编辑草稿 ↔ 请求（口径同桌面 `scheduleRules.ts`）。「工作日」是「每周」选周一到周五的快捷方式。
struct TabScheduleDraft: Equatable, Sendable {
    enum Kind: String, CaseIterable, Identifiable, Sendable {
        case interval, daily, workdays, weekly, monthly, once, cron
        var id: String { rawValue }
        var label: String {
            switch self {
            case .interval: "每隔一段时间"
            case .daily: "每天"
            case .workdays: "工作日"
            case .weekly: "每周"
            case .monthly: "每月"
            case .once: "仅一次"
            case .cron: "自定义（cron）"
            }
        }
        var usesTimes: Bool { self == .daily || self == .workdays || self == .weekly || self == .monthly }
    }

    var name = ""
    var prompt = ""
    var kind = Kind.interval
    var every = 30
    var unit = TabScheduleRule.Unit.minutes
    /// 每隔：只在这几天（空 = 每天）。
    var intervalDays: Set<Int> = []
    var times = ["09:00"]
    var weekdays: Set<Int> = [1]
    var monthDay = 1
    /// `YYYY-MM-DDTHH:MM`（电脑本地时间）；没动过就保持电脑端给的原文。
    var onceAt: String
    var cron = "*/30 9-18 * * 1-5"
    var windowOn = false
    var windowStart = "09:00"
    var windowEnd = "18:00"
    /// 手机上不提供编辑，原样带回（修改是整条替换）。
    var startDate: String?
    var endDate: String?
    var maxRuns: Int?
    var missed = TabScheduleOptions.Missed.catchUp
    var overlap = TabScheduleOptions.Overlap.skip

    init(now: Date = .now, calendar: Calendar = .current) {
        let tomorrow = calendar.date(byAdding: .day, value: 1, to: now) ?? now
        onceAt = Self.wallClock(calendar.date(bySettingHour: 9, minute: 0, second: 0, of: tomorrow) ?? tomorrow, calendar)
    }

    init(_ schedule: TabSchedule, now: Date = .now) {
        self.init(now: now)
        name = schedule.name ?? ""
        prompt = schedule.prompt
        switch schedule.rule {
        case .interval(let every, let unit, let days):
            kind = .interval
            self.every = every
            self.unit = unit
            intervalDays = Set(days)
        case .daily(let times):
            kind = .daily
            self.times = times
        case .weekly(let days, let times):
            weekdays = Set(days)
            kind = weekdays == Set(TabScheduleText.workdays) ? .workdays : .weekly
            self.times = times
        case .monthly(let day, let times):
            kind = .monthly
            monthDay = day
            self.times = times
        case .once(let at):
            kind = .once
            onceAt = at
        case .cron(let expr):
            kind = .cron
            cron = expr
        case .unknown: break
        }
        let options = schedule.options
        if let window = options.window {
            windowOn = true
            windowStart = window.start
            windowEnd = window.end
        }
        startDate = options.startDate
        endDate = options.endDate
        maxRuns = options.maxRuns
        missed = options.missed
        overlap = options.overlap
    }

    private var cleanTimes: [String] { Set(times).sorted() }

    var rule: TabScheduleRule {
        switch kind {
        case .interval: .interval(every: max(1, every), unit: unit, days: intervalDays.sorted())
        case .daily: .daily(times: cleanTimes)
        case .workdays: .weekly(days: TabScheduleText.workdays, times: cleanTimes)
        case .weekly: .weekly(days: weekdays.sorted(), times: cleanTimes)
        case .monthly: .monthly(day: monthDay, times: cleanTimes)
        case .once: .once(at: onceAt)
        case .cron: .cron(expr: cron.trimmingCharacters(in: .whitespaces))
        }
    }

    var options: TabScheduleOptions {
        // 一次性没有「时间段 / 截止日期 / 次数」可言
        guard kind != .once else { return TabScheduleOptions(missed: missed, overlap: overlap) }
        return TabScheduleOptions(window: windowOn ? .init(start: windowStart, end: windowEnd) : nil,
                                  startDate: startDate, endDate: endDate, maxRuns: maxRuns,
                                  missed: missed, overlap: overlap)
    }

    /// `target` 只在新建时给：修改不换标签。
    func request(for target: TabScheduleTarget?) -> SetTabScheduleRequest {
        SetTabScheduleRequest(tabId: target?.tabId, sessionId: target?.sessionId, tabTitle: target?.title,
                              tabKind: target?.kind, paneId: target?.paneId, projectPath: target?.projectPath,
                              cliTool: target?.cliTool, name: nonEmpty(name.trimmingCharacters(in: .whitespaces)),
                              prompt: prompt.trimmingCharacters(in: .whitespacesAndNewlines), rule: rule, options: options)
    }

    /// 规则本身还填不全（不必去问电脑端）。
    var ruleProblem: String? {
        if kind == .weekly && weekdays.isEmpty { return "至少选一天" }
        if kind == .cron && cron.split(whereSeparator: \.isWhitespace).count != 5 { return "cron 需要 5 个字段（分 时 日 月 周）" }
        return nil
    }

    var canSave: Bool {
        ruleProblem == nil && !prompt.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    // MARK: 日期与时刻（文本 ↔ 选择器；都是墙上时间，不做时区换算）

    static func wallClock(_ date: Date, _ calendar: Calendar = .current) -> String { format(date, "yyyy-MM-dd'T'HH:mm", calendar) }
    static func day(_ date: Date, _ calendar: Calendar = .current) -> String { format(date, "yyyy-MM-dd", calendar) }
    static func time(_ date: Date, _ calendar: Calendar = .current) -> String { format(date, "HH:mm", calendar) }

    /// 带时区的（RFC 3339）按时刻换算，其余按墙上时间读。
    static func parseOnce(_ text: String, _ calendar: Calendar = .current) -> Date? {
        parseISO8601(text) ?? parse(String(text.prefix(16)).replacingOccurrences(of: " ", with: "T"), "yyyy-MM-dd'T'HH:mm", calendar)
    }
    static func parseDay(_ text: String, _ calendar: Calendar = .current) -> Date? { parse(text, "yyyy-MM-dd", calendar) }
    static func parseTime(_ text: String, _ calendar: Calendar = .current) -> Date? {
        let parts = text.split(separator: ":").compactMap { Int($0) }
        guard parts.count >= 2 else { return nil }
        return calendar.date(bySettingHour: parts[0], minute: parts[1], second: 0, of: .now)
    }

    private static func formatter(_ pattern: String, _ calendar: Calendar) -> DateFormatter {
        let formatter = DateFormatter()
        formatter.locale = Locale(identifier: "en_US_POSIX")
        formatter.calendar = Calendar(identifier: .gregorian)
        formatter.timeZone = calendar.timeZone
        formatter.dateFormat = pattern
        return formatter
    }
    private static func format(_ date: Date, _ pattern: String, _ calendar: Calendar) -> String {
        formatter(pattern, calendar).string(from: date)
    }
    private static func parse(_ text: String, _ pattern: String, _ calendar: Calendar) -> Date? {
        formatter(pattern, calendar).date(from: text)
    }
}
