import Foundation

/// 工作区首页 / 工作空间内 / 全部历史里的一条会话：会话索引条目 + 它此刻是否还活着。
struct SessionRow: Identifiable, Equatable {
    var computerId: String
    var entry: SessionIndexEntry
    var title: String
    /// 仍在跑的会话卡（终端 tab 里同一张）；已结束为 nil。
    var live: MirrorCard?
    /// 跑它的环境：运行配置的短名（如 reclaude / qlaude）；认不出为 nil。
    var environment: String? = nil

    var id: String { computerId + "|" + entry.sessionId }
    var time: Int64 { entry.mtimeMs }
    var phase: SessionPhase? { live?.phase }

    /// 第二行：最近进展；没有进展摘要、标题又不是取自首条输入时退到首条输入。
    var summary: String {
        let last = readableSessionLine(entry.lastSummary)
        if !last.isEmpty { return last }
        let first = readableSessionLine(entry.firstPrompt)
        return first == title ? "" : first
    }

    /// 副标题：还在跑的会话优先显示你最后说的话。
    var subtitle: String { LastPrompt.line(live?.info.lastPrompt, title: title) ?? summary }

    /// 能直接续接的 CLI（启动接口只认 claude / codex）。
    var resumableTool: CliTool? {
        CliTool(rawValue: entry.cliTool).flatMap { $0 == .none ? nil : $0 }
    }

    /// 所在位置：工作空间名，项目名不同再补上。
    var place: String {
        let workspace = nonEmpty(entry.workspaceName) ?? ""
        let project = nonEmpty(entry.projectName) ?? pathBasename(entry.cwd)
        if workspace.isEmpty { return project }
        return project.isEmpty || project == workspace ? workspace : workspace + " / " + project
    }
}

enum WorkspaceSort: String, CaseIterable, Identifiable {
    case recent, name
    var id: String { rawValue }
    var label: String { self == .recent ? "最近使用" : "名称" }
}

/// 工作区改版的纯逻辑：会话行、归属、排序、筛选、按天分组。视图只负责摆放。
enum WorkspaceHome {
    /// 会话索引 → 会话行（按最后活动时间倒序）。读不出标题的不列。
    /// 活会话：索引的 sessionId 是 CLI 的 resume id。同一个对话可能被续接过多次（多个 PTY），
    /// 启动记录的时间戳还可能相同、顺序不定——所以要看它名下**所有** PTY，任何一个还活着就算活着；
    /// 电脑布局里标签记的 resume id 也算一条线索。认错成「已结束」会让手机再续接一份，同一个对话分叉。
    static func rows(computerId: String, index: [SessionIndexEntry], history: [LaunchRecord],
                     cards: [MirrorCard], profiles: [LaunchProfileOption] = []) -> [SessionRow] {
        let live = liveCardsByResume(history: history, cards: cards)
        let environments = environments(index: index, history: history, profiles: profiles)
        var seen = Set<String>()
        var rows: [SessionRow] = []
        for entry in index where seen.insert(entry.sessionId).inserted {
            let title = entry.displayTitle
            guard !title.isEmpty else { continue }
            rows.append(SessionRow(computerId: computerId, entry: entry, title: title, live: live[entry.sessionId],
                                   environment: environments[entry.sessionId]))
        }
        return rows.enumerated().sorted { a, b in
            a.element.time != b.element.time ? a.element.time > b.element.time : a.offset < b.offset
        }.map(\.element)
    }

    /// resume id → 环境短名。启动记录里记了配置的直接用；没记的看对话存在哪个数据目录——
    /// 那个目录里记过配置的对话都用同一份才跟着算，有两份以上就不猜。都没有时退到登录账号名。
    static func environments(index: [SessionIndexEntry], history: [LaunchRecord],
                             profiles: [LaunchProfileOption]) -> [String: String] {
        let known = Dictionary(profiles.map { ($0.id, $0) }, uniquingKeysWith: { a, _ in a })
        var recorded: [String: (at: String, profile: String)] = [:]
        for record in history {
            guard let resume = nonEmpty(record.resumeSessionId), let profile = nonEmpty(record.launchProfileId),
                  known[profile] != nil else { continue }
            let at = record.launchedAt ?? ""
            if let old = recorded[resume], old.at >= at { continue }
            recorded[resume] = (at, profile)
        }
        func root(_ entry: SessionIndexEntry) -> String? {
            ResumePlan.clientRoot(entry.filePath).map { entry.cliTool + "|" + $0 }
        }
        var byRoot: [String: Set<String>] = [:]
        for entry in index {
            guard let profile = recorded[entry.sessionId]?.profile, let root = root(entry) else { continue }
            byRoot[root, default: []].insert(profile)
        }
        var out: [String: String] = [:]
        for entry in index where out[entry.sessionId] == nil {
            let shared = root(entry).flatMap { byRoot[$0] }.flatMap { $0.count == 1 ? $0.first : nil }
            if let profile = (recorded[entry.sessionId]?.profile ?? shared).flatMap({ known[$0] }) {
                out[entry.sessionId] = profile.shortLabel(cli: entry.cliTool)
            } else if let account = entry.providerAccountName.flatMap(nonEmpty) {
                out[entry.sessionId] = account
            }
        }
        return out
    }

    /// resume id → 正在跑的会话卡。多个都活着时优先电脑布局里的（有标签），其次最近有输出的。
    static func liveCardsByResume(history: [LaunchRecord], cards: [MirrorCard]) -> [String: MirrorCard] {
        let alive = cards.filter { $0.phase != .exited && !$0.isAgentChat }
        let byPty = Dictionary(alive.map { ($0.sessionId, $0) }, uniquingKeysWith: { a, _ in a })
        var candidates: [String: [MirrorCard]] = [:]
        for record in history {
            guard let resume = nonEmpty(record.resumeSessionId), let pty = nonEmpty(record.ptySessionId),
                  let card = byPty[pty] else { continue }
            candidates[resume, default: []].append(card)
        }
        for card in alive {
            if let resume = card.tab?.resumeId.flatMap(nonEmpty) { candidates[resume, default: []].append(card) }
        }
        return candidates.compactMapValues { cards in
            cards.max { a, b in
                let inLayoutA = a.tab != nil, inLayoutB = b.tab != nil
                if inLayoutA != inLayoutB { return !inLayoutA }
                return (a.info.lastOutputAt ?? 0) < (b.info.lastOutputAt ?? 0)
            }
        }
    }

    /// path 是否就是 root 或在 root 之下（按规范化路径比，避免 /a/bc 被当成 /a/b 的子目录）。
    static func isInside(_ path: String, _ root: String) -> Bool {
        let p = normalizeProjectPath(path), r = normalizeProjectPath(root)
        guard !p.isEmpty, !r.isEmpty else { return false }
        return p == r || p.hasPrefix(r.hasSuffix("/") ? r : r + "/")
    }

    static func belongs(_ row: SessionRow, to project: WorkspaceProject) -> Bool {
        isInside(row.entry.cwd, project.path)
    }

    /// 会话属于某工作空间：cwd 在工作空间路径或它的项目之下；都对不上时才看索引记的工作空间名。
    static func belongs(_ row: SessionRow, to workspace: Workspace) -> Bool {
        contains(workspace, cwd: row.entry.cwd) || nonEmpty(row.entry.workspaceName) == workspace.name
    }

    /// 目录在工作空间路径或它的某个项目之下。
    static func contains(_ workspace: Workspace, cwd: String) -> Bool {
        if let path = workspace.trimmedPath, isInside(cwd, path) { return true }
        return workspace.projects.contains { isInside(cwd, $0.path) }
    }

    /// 每个工作空间最后一次被用到的时间（毫秒）：它的会话的最后活动与启动记录取较晚者；没用过的不在表里。
    static func lastUsed(_ workspaces: [Workspace], rows: [SessionRow], history: [LaunchRecord]) -> [String: Int64] {
        var out: [String: Int64] = [:]
        for workspace in workspaces {
            var latest = rows.first { belongs($0, to: workspace) }?.time ?? 0
            for record in history {
                let named = nonEmpty(record.workspaceName) == workspace.name
                let inProject = record.projectPath.map { path in
                    workspace.projects.contains { isInside(path, $0.path) }
                } ?? false
                guard named || inProject,
                      let date = record.launchedAt.flatMap(parseLooseISO8601) else { continue }
                latest = max(latest, Int64(date.timeIntervalSince1970 * 1000))
                break // 启动历史本身按时间倒序，第一条命中的就是最新的
            }
            if latest > 0 { out[workspace.id] = latest }
        }
        return out
    }

    /// 置顶永远在前；「最近使用」按最后使用时间倒序（没用过的按名称排在后面），「名称」按显示名。
    static func ordered(_ workspaces: [Workspace], lastUsed: [String: Int64], sort: WorkspaceSort) -> [Workspace] {
        workspaces.sorted { a, b in
            if a.isPinned != b.isPinned { return a.isPinned }
            if sort == .recent {
                let x = lastUsed[a.id] ?? 0, y = lastUsed[b.id] ?? 0
                if x != y { return x > y }
            }
            return a.displayName.localizedStandardCompare(b.displayName) == .orderedAscending
        }
    }

    static func normalizedQuery(_ text: String) -> String {
        text.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
    }

    private static func contains(_ haystack: String?, _ query: String) -> Bool {
        (haystack ?? "").lowercased().contains(query)
    }

    /// query 已经过 `normalizedQuery`；空串匹配一切。
    static func matches(_ row: SessionRow, _ query: String) -> Bool {
        query.isEmpty || contains(row.title, query) || contains(row.entry.lastSummary, query)
            || contains(row.entry.firstPrompt, query) || contains(row.live?.info.lastPrompt, query) || contains(row.place, query)
            || contains(row.environment, query)
    }

    static func matches(_ project: WorkspaceProject, _ query: String) -> Bool {
        query.isEmpty || contains(project.displayName, query) || contains(project.path, query)
    }

    /// 工作空间名命中，或它的任一项目命中。
    static func matches(_ workspace: Workspace, _ query: String) -> Bool {
        query.isEmpty || contains(workspace.displayName, query) || contains(workspace.name, query)
            || workspace.projects.contains { matches($0, query) }
    }

    struct DayGroup<Row>: Identifiable {
        var label: String
        var rows: [Row]
        var id: String { label }
    }

    /// 按天分组（输入已按时间倒序）：今天 / 昨天 / 更早的给「M月d日」，跨年带年份。
    static func dayGroups<Row: HistoryTimed>(_ rows: [Row], now: Date = .now,
                                             calendar: Calendar = .current) -> [DayGroup<Row>] {
        var groups: [DayGroup<Row>] = []
        for row in rows {
            let label = dayLabel(Date(timeIntervalSince1970: Double(row.time) / 1000), now: now, calendar: calendar)
            if groups.last?.label == label {
                groups[groups.count - 1].rows.append(row)
            } else {
                groups.append(DayGroup(label: label, rows: [row]))
            }
        }
        return groups
    }

    static func dayLabel(_ date: Date, now: Date, calendar: Calendar) -> String {
        let days = calendar.dateComponents([.day], from: calendar.startOfDay(for: date),
                                           to: calendar.startOfDay(for: now)).day ?? 0
        if days <= 0 { return "今天" }
        if days == 1 { return "昨天" }
        let parts = calendar.dateComponents([.year, .month, .day], from: date)
        let sameYear = parts.year == calendar.component(.year, from: now)
        let monthDay = "\(parts.month ?? 0)月\(parts.day ?? 0)日"
        return sameYear ? monthDay : "\(parts.year ?? 0)年" + monthDay
    }

    /// 元信息行：位置 · CLI · 环境 · 相对时间。
    static func meta(_ row: SessionRow, showPlace: Bool = true, now: Date = .now) -> String {
        let ago = row.time > 0 ? shortRelative(dateFromMillis(row.time), now: now) : nil
        return [showPlace ? row.place : "", cliDisplayName(row.entry.cliTool), row.environment ?? "", ago ?? ""]
            .filter { !$0.isEmpty }.joined(separator: " · ")
    }

    /// 工作空间行右侧的活会话汇总：最要紧的那一类（等你 > 在跑 > 空闲）及其个数。
    static func liveSummary(_ phases: [SessionPhase]) -> String {
        let waiting = phases.filter { $0 == .waiting }.count
        if waiting > 0 { return "\(waiting) 等你" }
        let failed = phases.filter { $0 == .failed }.count
        if failed > 0 { return "\(failed) 出错" }
        let running = phases.filter { $0 == .running }.count
        if running > 0 { return "\(running) 在跑" }
        let idle = phases.filter { $0 == .idle }.count
        return idle > 0 ? "\(idle) 空闲" : ""
    }

    /// 状态词：活会话用相位，已结束的看能不能续接。
    static func statusText(_ row: SessionRow) -> String {
        switch row.phase {
        case .waiting?: "等你回复"
        case .failed?: "出错"
        case .running?: "运行中"
        case .idle?: "空闲"
        default: row.resumableTool == nil ? "已结束" : "可续接"
        }
    }
}
