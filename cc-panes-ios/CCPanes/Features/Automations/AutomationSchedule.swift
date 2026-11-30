import Foundation

/// 日程预设 ↔ 5 字段 cron（桌面 `web/components/settings/automationsCron.ts` 的 Swift 版，口径一致）。
struct AutomationSchedule: Equatable, Sendable {
    enum Preset: String, CaseIterable, Identifiable, Sendable {
        case hourly, daily, weekdays, weekly, custom
        var id: String { rawValue }
        var label: String {
            switch self {
            case .hourly: "每小时"
            case .daily: "每天"
            case .weekdays: "工作日"
            case .weekly: "每周"
            case .custom: "自定义（cron）"
            }
        }
    }

    var preset: Preset
    /// HH:MM（daily / weekdays / weekly 用）。
    var time: String
    /// 0-6，周日 = 0（对齐 cron）。
    var weekday: Int
    /// custom 时的原始 cron。
    var cron: String

    static let weekdayLabels = ["周日", "周一", "周二", "周三", "周四", "周五", "周六"]

    static func daily(_ time: String) -> Self { .init(preset: .daily, time: time, weekday: 1, cron: "") }
    static func weekdays(_ time: String) -> Self { .init(preset: .weekdays, time: time, weekday: 1, cron: "") }
    static func weekly(_ weekday: Int, _ time: String) -> Self { .init(preset: .weekly, time: time, weekday: weekday, cron: "") }

    var cronExpression: String {
        let parts = time.split(separator: ":")
        let hour = Self.clamp(parts.first.map(String.init), 0, 23, 9)
        let minute = Self.clamp(parts.dropFirst().first.map(String.init), 0, 59, 0)
        switch preset {
        case .hourly: return "0 * * * *"
        case .daily: return "\(minute) \(hour) * * *"
        case .weekdays: return "\(minute) \(hour) * * 1-5"
        case .weekly: return "\(minute) \(hour) * * \(weekday)"
        case .custom: return cron.trimmingCharacters(in: .whitespaces)
        }
    }

    /// 已保存的 cron 反推预设；对不上的一律归 custom。
    static func parse(_ schedule: String) -> Self {
        let cron = schedule.trimmingCharacters(in: .whitespaces)
        let fallback = Self(preset: .custom, time: "09:00", weekday: 1, cron: cron)
        if cron == "0 * * * *" { return .init(preset: .hourly, time: "09:00", weekday: 1, cron: cron) }
        let fields = cron.split(separator: " ", omittingEmptySubsequences: false).map(String.init)
        guard fields.count == 5, fields[2] == "*", fields[3] == "*",
              let minute = Int(fields[0]), fields[0].count <= 2,
              let hour = Int(fields[1]), fields[1].count <= 2 else { return fallback }
        let time = String(format: "%02d:%02d", hour, minute)
        switch fields[4] {
        case "*": return .init(preset: .daily, time: time, weekday: 1, cron: cron)
        case "1-5": return .init(preset: .weekdays, time: time, weekday: 1, cron: cron)
        case let day where day.count == 1 && Int(day).map { (0...6).contains($0) } == true:
            return .init(preset: .weekly, time: time, weekday: Int(day)!, cron: cron)
        default: return fallback
        }
    }

    /// 「每天 09:00」「每周一 09:00」；对不上预设的显示原始 cron。
    static func describe(_ schedule: String) -> String {
        let parsed = parse(schedule)
        switch parsed.preset {
        case .hourly: return Preset.hourly.label
        case .daily, .weekdays: return "\(parsed.preset.label) \(parsed.time)"
        case .weekly: return "每\(weekdayLabels[parsed.weekday]) \(parsed.time)"
        case .custom: return parsed.cron
        }
    }

    /// 下次运行：今天 / 明天 HH:MM，更远显示「M月d日 周X HH:MM」。
    static func describeNextRun(_ millis: Int64?, now: Date = Date(), calendar: Calendar = .current) -> String {
        guard let millis, millis > 0 else { return "—" }
        let target = Date(timeIntervalSince1970: Double(millis) / 1000)
        let time = format(target, "HH:mm", calendar)
        let days = calendar.dateComponents([.day], from: calendar.startOfDay(for: now),
                                           to: calendar.startOfDay(for: target)).day ?? 0
        if days == 0 { return "今天 \(time)" }
        if days == 1 { return "明天 \(time)" }
        let weekday = weekdayLabels[(calendar.component(.weekday, from: target) - 1) % 7]
        return "\(format(target, "M月d日", calendar)) \(weekday) \(time)"
    }

    static func formatMillis(_ millis: Int64?, calendar: Calendar = .current) -> String {
        guard let millis, millis > 0 else { return "—" }
        return format(Date(timeIntervalSince1970: Double(millis) / 1000), "yyyy/M/d HH:mm:ss", calendar)
    }

    private static func format(_ date: Date, _ pattern: String, _ calendar: Calendar) -> String {
        let formatter = DateFormatter()
        formatter.calendar = calendar
        formatter.timeZone = calendar.timeZone
        formatter.locale = Locale(identifier: "zh_CN")
        formatter.dateFormat = pattern
        return formatter.string(from: date)
    }

    private static func clamp(_ raw: String?, _ low: Int, _ high: Int, _ fallback: Int) -> Int {
        guard let raw, let value = Int(raw) else { return fallback }
        return min(high, max(low, value))
    }
}

/// 编辑草稿 ↔ 定义（桌面 `automationDraft.ts`）。
struct AutomationDraft: Equatable, Sendable {
    var id = ""
    var name = ""
    var prompt = ""
    var cwd = ""
    var workspaceName = ""
    var engineId = ""
    var schedule = AutomationSchedule(preset: .daily, time: "09:00", weekday: 1, cron: "0 9 * * *")
    var enabled = true
    var graceMinutes = 10
    var timeoutMinutes = 30
    var autoApprove = true
    var createdAt: Int64 = 0

    init(engineId: String = "", workspaceName: String = "", cwd: String = "") {
        self.engineId = engineId
        self.workspaceName = workspaceName
        self.cwd = cwd
    }

    init(_ def: AutomationDef, inferredWorkspace: String) {
        id = def.id
        name = def.name
        prompt = def.prompt
        cwd = def.cwd
        workspaceName = def.workspaceName ?? inferredWorkspace
        engineId = def.engineId
        schedule = AutomationSchedule.parse(def.schedule)
        enabled = def.enabled
        graceMinutes = def.graceMinutes
        timeoutMinutes = def.timeoutMinutes
        autoApprove = def.autoApprove
        createdAt = def.createdAt
    }

    var canSave: Bool {
        !name.trimmingCharacters(in: .whitespaces).isEmpty
            && !prompt.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            && !cwd.trimmingCharacters(in: .whitespaces).isEmpty
            && !engineId.isEmpty
    }

    var def: AutomationDef {
        AutomationDef(id: id, name: name.trimmingCharacters(in: .whitespaces), prompt: prompt,
                      cwd: cwd.trimmingCharacters(in: .whitespaces),
                      workspaceName: workspaceName.isEmpty ? nil : workspaceName, engineId: engineId,
                      schedule: schedule.cronExpression, enabled: enabled, graceMinutes: graceMinutes,
                      timeoutMinutes: timeoutMinutes, autoApprove: autoApprove, createdAt: createdAt)
    }

    /// 从模板预填名称 / Prompt / 日程。
    mutating func apply(_ template: AutomationTemplate) {
        name = template.title
        prompt = template.prompt
        schedule = template.schedule
    }
}

/// 模板库（桌面 `automationTemplates.ts` + i18n `automations.templates.*` 的中文文案）。
/// 桌面的模板同样是前端常量，不经后端。
struct AutomationTemplate: Identifiable, Sendable {
    let id: String
    let emoji: String
    let schedule: AutomationSchedule
    let title: String
    let description: String
    let prompt: String

    static let all: [AutomationTemplate] = [
        .init(id: "standup", emoji: "☕️", schedule: .weekdays("09:00"), title: "每日站会摘要",
              description: "工作日早上汇总昨天的提交、未合并的分支和待处理事项。",
              prompt: "汇总这个仓库过去 24 小时的 git 提交（作者、要点），列出尚未合并的本地分支和工作区里未提交的改动，最后给出今天最值得先做的 3 件事。输出简洁的 Markdown。"),
        .init(id: "testPatrol", emoji: "🧪", schedule: .daily("08:30"), title: "测试巡检",
              description: "每天跑一遍测试，有失败时说明原因和可能的修复。",
              prompt: "运行这个项目的测试套件。全部通过就只回复一句通过和用时；有失败时，对每个失败用例给出报错摘要、最可能的原因和建议的修复位置（文件:行）。不要直接修改代码。"),
        .init(id: "dependencyAudit", emoji: "🛡️", schedule: .weekly(1, "10:00"), title: "依赖安全检查",
              description: "每周一检查依赖的已知漏洞和过期版本。",
              prompt: "检查这个项目的依赖：运行适用的审计命令（如 npm audit、cargo audit、pip-audit），列出有已知漏洞的包、严重程度和可升级到的安全版本，再列出落后超过一个大版本的依赖。不要修改锁文件。"),
        .init(id: "weeklyReport", emoji: "📝", schedule: .weekly(5, "17:30"), title: "周报草稿",
              description: "每周五傍晚根据本周提交起草一份周报。",
              prompt: "根据这个仓库本周（周一至今）的 git 提交，起草一份周报：按功能/修复/重构分组，每组列要点，最后写下周计划的建议。用中文 Markdown。"),
        .init(id: "todoSweep", emoji: "📌", schedule: .weekly(3, "16:00"), title: "整理 TODO",
              description: "每周扫一遍代码里的 TODO / FIXME，按紧急程度排好。",
              prompt: "扫描仓库中所有 TODO、FIXME、HACK 注释，按文件归类，标出看起来最紧急或已过期的条目，输出一张表（位置、内容、建议处理方式）。不要修改代码。"),
        .init(id: "branchCleanup", emoji: "🌿", schedule: .weekly(5, "18:00"), title: "清理分支",
              description: "每周五列出已合并或长期不动的分支，供你确认删除。",
              prompt: "列出这个仓库里已合并到主分支或超过 30 天没有新提交的本地和远程分支，附最后提交时间和作者。只给清单和建议，不要删除任何分支。"),
        .init(id: "docsDrift", emoji: "📚", schedule: .weekly(2, "11:00"), title: "文档同步检查",
              description: "每周检查文档与代码是否脱节。",
              prompt: "对比 README 和 docs/ 目录里的说明与当前代码，找出已经过时的命令、配置项、文件路径或接口描述，逐条给出位置和建议的修改。不要直接改文件。"),
        .init(id: "logTriage", emoji: "🚨", schedule: .daily("07:30"), title: "错误日志巡检",
              description: "每天早上查看最近的错误日志，归类并找出新出现的问题。",
              prompt: "查看这个项目最近 24 小时的错误日志（日志位置按项目约定查找），按错误类型归类并计数，标出今天新出现的错误，给出最值得优先处理的一条及原因。"),
    ]
}

/// 从 cwd 反推所属工作空间（编辑旧定义时用，桌面 `inferWorkspaceName`）。
func inferAutomationWorkspace(_ workspaces: [Workspace], cwd: String) -> String {
    guard !cwd.isEmpty else { return "" }
    return workspaces.first { $0.projects.contains { $0.path == cwd } }?.name ?? ""
}
