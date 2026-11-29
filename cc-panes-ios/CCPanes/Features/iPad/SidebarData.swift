import Foundation
import Observation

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

    init(sessionId: String, cliTool: String, cwd: String, projectName: String = "", workspaceName: String? = nil,
         firstPrompt: String = "", title: String? = nil, lastSummary: String = "", mtimeMs: Int64 = 0) {
        self.sessionId = sessionId
        self.cliTool = cliTool
        self.cwd = cwd
        self.projectName = projectName
        self.workspaceName = workspaceName
        self.firstPrompt = firstPrompt
        self.title = title
        self.lastSummary = lastSummary
        self.mtimeMs = mtimeMs
    }

    private enum CodingKeys: String, CodingKey {
        case sessionId, cliTool, cwd, projectName, workspaceName, firstPrompt, title, lastSummary, mtimeMs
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
    }

    /// 会话标题：CLI 自带标题 > 首条输入第一行 > 最近进展第一行；都读不出为空串。
    var displayTitle: String {
        let own = (title ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        if !own.isEmpty { return own }
        let prompt = SidebarText.readableLine(firstPrompt)
        return prompt.isEmpty ? SidebarText.readableLine(lastSummary) : prompt
    }
}

/// `/api/providers` 元素：只取工作空间行徽章需要的名字。
struct ProviderSummary: Decodable, Sendable, Equatable {
    var id: String
    var name: String
}

extension APIClient {
    func sessionIndex(limit: Int = 200) async throws -> [SessionIndexEntry] {
        try await get("/api/session-index", query: [URLQueryItem(name: "scope", value: "all"),
                                                   URLQueryItem(name: "limit", value: String(limit))])
    }

    func providers() async throws -> [ProviderSummary] { try await get("/api/providers") }
}

/// 侧栏补充数据（每台电脑一份，侧栏可见时 60s 一轮，同桌面 useFirstPromptIndex 节奏）：
/// 会话索引（树里的会话标题 + 「最近」）、Agent 对话历史（「最近」）、Provider 名（工作空间行徽章）。
/// 任一接口失败（旧版电脑端没有）都只是少显示，保留上一轮结果。
@MainActor
@Observable
final class SidebarDataModel {
    private(set) var index: [SessionIndexEntry] = []
    private(set) var chatHistory: [AcpHistoryEntry] = []
    private(set) var providers: [ProviderSummary] = []
    private(set) var computerId: String?

    static let refreshInterval: Duration = .seconds(60)

    /// resumeId → 索引条目（会话卡标题）。
    var labels: [String: SessionIndexEntry] {
        Dictionary(index.map { ($0.sessionId, $0) }, uniquingKeysWith: { a, _ in a })
    }

    func providerName(_ id: String?) -> String? {
        guard let id else { return nil }
        return providers.first { $0.id == id }?.name
    }

    func reset(for computerId: String) {
        guard computerId != self.computerId else { return }
        self.computerId = computerId
        index = []
        chatHistory = []
        providers = []
    }

    func refresh(api: APIClient?, chats: (any AcpService)?) async {
        async let entries = Self.capture { try await api?.sessionIndex() }
        async let history = Self.capture { try await chats?.history() }
        async let list = Self.capture { try await api?.providers() }
        let (e, h, p) = await (entries, history, list)
        if let e { index = e }
        if let h { chatHistory = h }
        if let p { providers = p }
    }

    func poll(api: APIClient?, chats: (any AcpService)?) async {
        while !Task.isCancelled {
            await refresh(api: api, chats: chats)
            try? await Task.sleep(for: Self.refreshInterval)
        }
    }

    nonisolated private static func capture<T: Sendable>(_ body: @Sendable () async throws -> T?) async -> T? {
        try? await body()
    }
}
