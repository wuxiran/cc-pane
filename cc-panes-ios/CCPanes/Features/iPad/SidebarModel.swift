import Foundation

// iPad 侧栏的纯展示规则，逐条对齐桌面端（无 SwiftUI 依赖，单测覆盖）：
// - 状态九态 + 严重序 + 形状/实心/词：web/lib/statusPresentation.ts
// - 项目头像缩写与配色：web/components/sidebar/sessionCardModel.ts
// - 紧凑相对时间、引擎序列、会话标题优先级：同上
// - 会话索引条目标题：web/components/sessions/sessionEntryText.ts

/// 桌面终端状态（`TerminalStatusType`）。原文来自 `/api/sessions` 的 status。
enum DesktopStatus: String, CaseIterable, Sendable {
    case error, waitingInput, compacting, toolRunning, thinking, initializing, active, idle, exited

    enum Shape: Sendable { case circle, diamond, triangle }
    /// 颜色语义（视图层映射成具体颜色）：danger 红 / warning 琥珀 / accent2 运行色 / tertiary 灰 / success 绿。
    enum Tone: Sendable { case danger, warning, accent2, tertiary, success }

    /// 未知原文返回 nil（桌面同样不画字形）。
    init?(raw: String?, exited: Bool = false) {
        if exited { self = .exited; return }
        guard let raw, let value = DesktopStatus(rawValue: raw) else { return nil }
        self = value
    }

    /// 严重序：数值越小越严重（error 0 … exited 8）。
    var severity: Int { Self.allCases.firstIndex(of: self) ?? Self.allCases.count }

    /// 状态词（dialogs.json 的 status*）。
    var label: String {
        switch self {
        case .error: "错误"
        case .waitingInput: "等待授权"
        case .compacting: "压缩上下文"
        case .toolRunning: "工具运行"
        case .thinking: "思考中"
        case .initializing: "启动中"
        case .active: "运行中"
        case .idle: "空闲"
        case .exited: "已退出"
        }
    }

    var shape: Shape {
        switch self {
        case .error: .triangle
        case .waitingInput: .diamond
        default: .circle
        }
    }

    var filled: Bool { self != .idle && self != .exited }

    var tone: Tone {
        switch self {
        case .error: .danger
        case .waitingInput: .warning
        case .compacting, .toolRunning, .thinking, .active: .accent2
        case .initializing, .idle, .exited: .tertiary
        }
    }

    var pulsing: Bool { self == .compacting || self == .toolRunning || self == .initializing }

    /// 忙碌态（`BUSY_STATUSES`）：任务视图「进行中」。
    var isBusy: Bool { self == .active || self == .thinking || self == .toolRunning || self == .compacting }

    /// 多个状态取最严重的；全空为 nil。
    static func worst(_ list: [DesktopStatus?]) -> DesktopStatus? {
        list.compactMap { $0 }.min { $0.severity < $1.severity }
    }
}

enum SidebarText {
    /// 单行展示：折叠换行与连续空白。
    static func oneLine(_ text: String?) -> String {
        (text ?? "").split(whereSeparator: \.isWhitespace).joined(separator: " ")
    }

    /// 标题规则：手动重命名 > 提炼标题 > 第一条提问 > 标签标题。
    static func sessionTitle(tabTitle: String, renamed: Bool, sessionTitle: String?, firstPrompt: String?) -> String {
        if renamed, !oneLine(tabTitle).isEmpty { return oneLine(tabTitle) }
        let title = oneLine(sessionTitle)
        if !title.isEmpty { return title }
        let prompt = oneLine(firstPrompt)
        if !prompt.isEmpty { return prompt }
        return oneLine(tabTitle).isEmpty ? tabTitle : oneLine(tabTitle)
    }

    /// 取第一行可读文字：去掉 `<…>` 标记与 Markdown 标题符号。
    static func readableLine(_ text: String?) -> String {
        guard let text, !text.isEmpty else { return "" }
        let stripped = text.replacingOccurrences(of: #"<[^>\n]*>?"#, with: " ", options: .regularExpression)
        for line in stripped.components(separatedBy: .newlines) {
            let cleaned = line.replacingOccurrences(of: #"^#+\s*"#, with: "", options: .regularExpression)
                .trimmingCharacters(in: .whitespaces)
            if !cleaned.isEmpty { return cleaned }
        }
        return ""
    }

    /// 紧凑相对时间：刚刚 / 5m / 3h / 2d / 超过一周给 M/D。
    static func compactRelative(_ date: Date, now: Date) -> String {
        let seconds = max(0, Int(now.timeIntervalSince(date)))
        if seconds < 60 { return "刚刚" }
        let minutes = seconds / 60
        if minutes < 60 { return "\(minutes)m" }
        let hours = minutes / 60
        if hours < 24 { return "\(hours)h" }
        let days = hours / 24
        if days < 7 { return "\(days)d" }
        let parts = Calendar.current.dateComponents([.month, .day], from: date)
        return "\(parts.month ?? 0)/\(parts.day ?? 0)"
    }

    /// 引擎序列去重：同一引擎只留最后一次出现（最近的在右）；空值丢弃。
    static func engineSequence(_ engines: [String?]) -> [String] {
        var result: [String] = []
        for engine in engines {
            guard let id = engine?.trimmingCharacters(in: .whitespaces), !id.isEmpty, id != "none" else { continue }
            result.removeAll { $0 == id }
            result.append(id)
        }
        return result
    }
}

/// 项目头像：缩写 + 稳定配色（同一项目名在桌面与 iPad 上颜色一致）。
enum ProjectAvatar {
    /// 配色候选（`--app-tag-*` 去掉灰），顺序与桌面一致。
    enum Tint: Int, CaseIterable, Sendable { case blue, green, purple, amber, pink, cyan, red }

    /// 缩写（最多两个字符，大写）：中日韩取首字；首段带数字取「首字母+首个数字」；多段取前两段首字母；
    /// 单段驼峰取前两个大写字母；否则前两个字符。
    static func initials(_ name: String) -> String {
        let trimmed = name.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let first = trimmed.first else { return "?" }
        if isCJK(first) { return String(first) }
        let segments = trimmed.split { !($0.isLetter || $0.isNumber) }.map(String.init)
        guard let head = segments.first else { return String(first).uppercased() }
        if let digit = head.dropFirst().first(where: \.isNumber) {
            return (String(head.first!) + String(digit)).uppercased()
        }
        if segments.count >= 2 { return (String(head.first!) + String(segments[1].first!)).uppercased() }
        let humps = head.filter(\.isUppercase)
        if humps.count >= 2 { return String(humps.prefix(2)) }
        return String(head.prefix(2)).uppercased()
    }

    static func tint(_ name: String) -> Tint {
        let key = name.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        return Tint.allCases[Int(stableHash(key) % UInt32(Tint.allCases.count))]
    }

    /// FNV-1a 32 位，按 UTF-16 码元（= JS charCodeAt）计算，与桌面同值。
    static func stableHash(_ text: String) -> UInt32 {
        var hash: UInt32 = 0x811c_9dc5
        for unit in text.utf16 {
            hash ^= UInt32(unit)
            hash = hash &* 0x0100_0193
        }
        return hash
    }

    private static func isCJK(_ char: Character) -> Bool {
        char.unicodeScalars.first.map { scalar in
            (0x3040...0x30FF).contains(scalar.value) || (0x3400...0x9FFF).contains(scalar.value)
                || (0xAC00...0xD7AF).contains(scalar.value)
        } ?? false
    }
}
