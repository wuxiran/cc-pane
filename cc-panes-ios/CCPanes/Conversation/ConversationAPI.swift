import Foundation

/// 终端会话的对话记录 / 按键写入（`GET /api/sessions/{id}/conversation` 等）。
/// 所有字段可缺失：旧服务端、shell 会话、resume id 尚未捕获都要能解码。
struct SessionConversationDTO: Decodable, Sendable, Equatable {
    var sessionId: String?
    var supported: Bool?
    var cliTool: String?
    var resumeSessionId: String?
    var status: String?
    var revision: String?
    var unchanged: Bool?
    var messages: [TranscriptMessageDTO]?
    var hasEarlier: Bool?
    var nextBeforeMessageId: String?
    var hasLater: Bool?
    var errorCode: String?
    var errorMessage: String?
    var pendingPrompt: PendingPromptDTO?
}

struct TranscriptMessageDTO: Decodable, Sendable, Equatable, Identifiable {
    var id: String
    var role: String
    var text: String
    var toolName: String?
    var timestampMs: Int64?
}

struct PendingPromptDTO: Decodable, Sendable, Equatable {
    struct Option: Decodable, Sendable, Equatable, Hashable {
        var key: String
        var label: String
    }
    var text: String?
    var options: [Option]?
}

/// 对话页的数据源（真实 API / 调试样例），便于测试注入。
@MainActor
protocol ConversationSource: AnyObject {
    func conversation(_ sessionId: String, limit: Int, before: String?, after: String?,
                      since: String?) async throws -> SessionConversationDTO
    func submit(_ sessionId: String, text: String) async throws
    func write(_ sessionId: String, data: String) async throws
}

extension APIClient {
    func conversation(_ id: String, limit: Int = 200, before: String? = nil, after: String? = nil,
                      since: String? = nil) async throws -> SessionConversationDTO {
        var query = [URLQueryItem(name: "limit", value: String(limit))]
        if let before { query.append(URLQueryItem(name: "before", value: before)) }
        if let after { query.append(URLQueryItem(name: "after", value: after)) }
        if let since { query.append(URLQueryItem(name: "since", value: since)) }
        return try await get("/api/sessions/\(id)/conversation", query: query)
    }

    /// 提交一行文本并回车（服务端按 CLI 处理提交键）。
    func submitSession(_ id: String, text: String) async throws {
        struct Body: Encodable { let text: String }
        let _: Ignored? = try await send("POST", "/api/sessions/\(id)/submit", body: Body(text: text))
    }

    /// 原样写入按键（数字选项、Esc、回车）。
    func writeSession(_ id: String, data: String) async throws {
        struct Body: Encodable { let data: String }
        let _: Ignored? = try await send("POST", "/api/sessions/\(id)/write", body: Body(data: data))
    }

    /// 登记一条启动记录（best-effort：失败时服务端建会话也会兜底补行）。
    func addLaunchRecord(launchId: String, projectPath: String, workspaceName: String?,
                         cliTool: CliTool) async {
        struct Body: Encodable {
            let projectId: String; let projectName: String; let projectPath: String
            let cliTool: String; let workspaceName: String?
        }
        let body = Body(projectId: launchId, projectName: pathBasename(projectPath), projectPath: projectPath,
                        cliTool: cliTool.rawValue, workspaceName: workspaceName)
        let _: Ignored? = try? await send("POST", "/api/launch-history", body: body)
    }

    /// 204 / 任意响应体都忽略。
    private struct Ignored: Decodable {
        init(from decoder: Decoder) throws {}
    }
}

/// 真实数据源。
@MainActor
final class APIConversationSource: ConversationSource {
    private let api: APIClient
    init(api: APIClient) { self.api = api }

    func conversation(_ sessionId: String, limit: Int, before: String?, after: String?,
                      since: String?) async throws -> SessionConversationDTO {
        try await api.conversation(sessionId, limit: limit, before: before, after: after, since: since)
    }
    func submit(_ sessionId: String, text: String) async throws { try await api.submitSession(sessionId, text: text) }
    func write(_ sessionId: String, data: String) async throws { try await api.writeSession(sessionId, data: data) }
}
