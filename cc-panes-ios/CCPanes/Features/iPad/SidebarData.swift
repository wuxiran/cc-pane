import Foundation
import Observation

/// `/api/providers` 元素：只取工作空间行徽章需要的名字。
struct ProviderSummary: Decodable, Sendable, Equatable {
    var id: String
    var name: String
}

extension APIClient {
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
