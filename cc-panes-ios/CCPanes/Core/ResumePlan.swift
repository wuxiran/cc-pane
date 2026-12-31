import Foundation

/// 续接前要想清楚的两件事：用哪份运行配置、这个对话是不是其实还在跑。
/// 电脑的窗口没开时，新对话的 id 可能没写进启动记录，只看启动记录两件事都会判错。
enum ResumePlan {
    /// 对话记录所在的数据目录（`…/projects/` 之前那段）。每个客户端各有自己的数据目录，
    /// 换一个客户端就找不到这段对话。认不出为 nil。
    static func clientRoot(_ transcript: String?) -> String? {
        guard let transcript else { return nil }
        let path = transcript.replacingOccurrences(of: "\\", with: "/")
        guard let range = path.range(of: "/projects/"), range.lowerBound > path.startIndex else { return nil }
        return String(path[..<range.lowerBound])
    }

    /// 这个对话最近一次**带配置**的启动；没续上的空记录不算。
    static func recordedProfile(of resumeId: String, in history: [LaunchRecord]) -> String? {
        latestProfile(history.filter { $0.resumeSessionId == resumeId })
    }

    /// 启动记录里没有配置时，按对话存在哪个数据目录推断：同一目录里最近一次启动用的那份。
    /// `profiles` = 电脑上现有的配置，已删掉的不用。
    static func inferredProfile(of resumeId: String, cli: String, history: [LaunchRecord],
                                index: [SessionIndexEntry], profiles: Set<String>) -> String? {
        let roots = Dictionary(index.filter { $0.cliTool == cli }.compactMap { entry in
            clientRoot(entry.filePath).map { (entry.sessionId, $0) }
        }, uniquingKeysWith: { a, _ in a })
        guard let root = roots[resumeId] else { return nil }
        return latestProfile(history.filter { record in
            guard record.cliTool == cli, let profile = nonEmpty(record.launchProfileId), profiles.contains(profile),
                  let resume = nonEmpty(record.resumeSessionId) else { return false }
            return roots[resume] == root
        })
    }

    private static func latestProfile(_ records: [LaunchRecord]) -> String? {
        records.filter { nonEmpty($0.launchProfileId) != nil }
            .max { ($0.launchedAt ?? "") < ($1.launchedAt ?? "") }?.launchProfileId
    }

    struct Candidate: Equatable, Sendable {
        var sessionId: String
        var startedAt: Date?
    }

    /// 可能正跑着这个对话的终端：同一 CLI、同一目录、还活着、没记下对话 id，并且是在对话最后一次更新之前启动的。
    /// 只是「可能」，要让用户自己认。新启动的在前。
    static func possiblyRunning(_ resumeId: String, cli: String, cwd: String, history: [LaunchRecord],
                                index: [SessionIndexEntry], alive: Set<String>) -> [Candidate] {
        let updated = index.first { $0.sessionId == resumeId && $0.mtimeMs > 0 }
            .map { Date(timeIntervalSince1970: Double($0.mtimeMs) / 1000) }
        let place = normalizeProjectPath(cwd)
        return unidentified(cli: cli, history: history, alive: alive)
            .filter { normalizeProjectPath(nonEmpty($0.launchCwd) ?? $0.projectPath ?? "") == place }
            .map { Candidate(sessionId: $0.ptySessionId ?? "", startedAt: date($0.launchedAt)) }
            .filter { candidate in
                guard let updated, let started = candidate.startedAt else { return true }
                return started <= updated
            }
            .sorted { ($0.startedAt ?? .distantPast) > ($1.startedAt ?? .distantPast) }
    }

    /// 活着、但启动记录里没有对话 id 的终端。
    static func unidentified(cli: String, history: [LaunchRecord], alive: Set<String>) -> [LaunchRecord] {
        history.filter { record in
            guard record.cliTool == cli, let pty = record.ptySessionId, alive.contains(pty) else { return false }
            let resume = nonEmpty(record.resumeSessionId)
            return resume == nil || resume == "new"
        }
    }

    /// 启动记录的时间（带微秒和时区的 ISO 8601）。
    static func date(_ text: String?) -> Date? {
        guard let text else { return nil }
        let whole = text.replacingOccurrences(of: #"\.\d+"#, with: "", options: .regularExpression)
        return ISO8601DateFormatter().date(from: whole)
    }

    /// CLI 说它那里没有这段对话 → 对话 id（没写出来为空串）；不是这种退出为 nil。
    static func missingConversation(in lines: [String]) -> String? {
        let text = lines.joined(separator: "\n")
        guard let hit = text.range(of: "No conversation found", options: [.caseInsensitive, .backwards]) else { return nil }
        let id = text[hit.upperBound...].range(of: #"[0-9a-fA-F]{8}(-[0-9a-fA-F]{4}){3}-[0-9a-fA-F]{12}"#,
                                               options: .regularExpression)
        return id.map { String(text[$0]) } ?? ""
    }
}
