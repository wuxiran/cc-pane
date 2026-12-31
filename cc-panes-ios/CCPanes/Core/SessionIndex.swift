import Foundation

/// `/api/session-index` 元素（桌面 `SessionIndexEntry` 的子集）：会话命名（CLI 标题 / 首条输入）+ 「最近」列表。
struct SessionIndexEntry: Decodable, Sendable, Equatable {
    var sessionId: String
    var cliTool: String
    var cwd: String
    var projectName: String
    var workspaceName: String?
    var firstPrompt: String
    var title: String?
    var lastSummary: String
    var mtimeMs: Int64
    /// 对话记录文件在电脑上的位置。
    var filePath: String? = nil
    /// 对话存在哪个登录账号的目录里；默认登录为 nil。
    var providerAccountName: String? = nil

    /// Claude 的子任务记录（`agent-…`）不是会话，续接必然失败，不列给用户。
    var isResumable: Bool { !(cliTool.lowercased() == "claude" && sessionId.hasPrefix("agent-")) }

    init(sessionId: String, cliTool: String, cwd: String, projectName: String = "", workspaceName: String? = nil,
         firstPrompt: String = "", title: String? = nil, lastSummary: String = "", mtimeMs: Int64 = 0,
         filePath: String? = nil) {
        self.sessionId = sessionId
        self.cliTool = cliTool
        self.cwd = cwd
        self.projectName = projectName
        self.workspaceName = workspaceName
        self.firstPrompt = firstPrompt
        self.title = title
        self.lastSummary = lastSummary
        self.mtimeMs = mtimeMs
        self.filePath = filePath
    }

    private enum CodingKeys: String, CodingKey {
        case sessionId, cliTool, cwd, projectName, workspaceName, firstPrompt, title, lastSummary, mtimeMs, filePath, providerAccountName
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        sessionId = try c.decode(String.self, forKey: .sessionId)
        cliTool = (try? c.decodeIfPresent(String.self, forKey: .cliTool)) ?? ""
        cwd = (try? c.decodeIfPresent(String.self, forKey: .cwd)) ?? ""
        projectName = (try? c.decodeIfPresent(String.self, forKey: .projectName)) ?? ""
        workspaceName = try? c.decodeIfPresent(String.self, forKey: .workspaceName)
        firstPrompt = (try? c.decodeIfPresent(String.self, forKey: .firstPrompt)) ?? ""
        title = try? c.decodeIfPresent(String.self, forKey: .title)
        lastSummary = (try? c.decodeIfPresent(String.self, forKey: .lastSummary)) ?? ""
        mtimeMs = ((try? c.decodeIfPresent(Int64.self, forKey: .mtimeMs)) ?? nil) ?? 0
        filePath = try? c.decodeIfPresent(String.self, forKey: .filePath)
        providerAccountName = try? c.decodeIfPresent(String.self, forKey: .providerAccountName)
    }

    /// 会话标题：CLI 自带标题 > 首条输入第一行 > 最近进展第一行；都读不出为空串。
    var displayTitle: String {
        let own = (title ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        if !own.isEmpty { return own }
        let prompt = readableSessionLine(firstPrompt)
        return prompt.isEmpty ? readableSessionLine(lastSummary) : prompt
    }
}

extension APIClient {
    func sessionIndex(limit: Int = 200) async throws -> [SessionIndexEntry] {
        // 旧版电脑端会把子任务记录混进来（能占七成），多取一些再筛，免得真正的会话被挤掉。
        let all: [SessionIndexEntry] = try await get("/api/session-index", query: [
            URLQueryItem(name: "scope", value: "all"), URLQueryItem(name: "limit", value: String(limit * 3)),
        ])
        return Array(all.filter(\.isResumable).prefix(limit))
    }
}

/// 取第一行可读文字：去掉 `<…>` 标记与 Markdown 标题符号。
func readableSessionLine(_ text: String?) -> String {
    guard let text, !text.isEmpty else { return "" }
    let stripped = text.replacingOccurrences(of: #"<[^>\n]*>?"#, with: " ", options: .regularExpression)
    for line in stripped.components(separatedBy: .newlines) {
        let cleaned = line.replacingOccurrences(of: #"^#+\s*"#, with: "", options: .regularExpression)
            .trimmingCharacters(in: .whitespaces)
        if !cleaned.isEmpty { return cleaned }
    }
    return ""
}
