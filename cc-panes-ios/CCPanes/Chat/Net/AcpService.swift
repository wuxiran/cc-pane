import Foundation

/// 「对话」后端抽象：真实实现走 cc-panes-web 的 `/api/acp/*` + `/ws/acp/{chatId}`
/// （AcpClient），调试用进程内 mock（MockAcpService，`-acpMock YES`）。
protocol AcpService: Sendable {
    func engines() async throws -> [AcpEngineInfo]
    func chats() async throws -> [AcpChatSummary]
    func history() async throws -> [AcpHistoryEntry]
    func create(engineId: String, cwd: String, resumeAcpSessionId: String?) async throws -> AcpChatSnapshot
    /// 指定运行配置新建（nil = 不指定）。
    func create(engineId: String, cwd: String, launchProfileId: String?) async throws -> AcpChatSnapshot
    /// 当前快照 + lastSeq（契约：`{snapshot,lastSeq}` 嵌套形状；不改动正文，仅用于头部信息）。
    func detail(chatId: String) async throws -> (AcpChatSnapshot, Int?)
    /// promptId：客户端生成，服务端写进 `user_prompt` 事件，用来按 id 抵消本地回显。
    func prompt(chatId: String, text: String, promptId: String) async throws
    /// 带图片的 prompt（ACP image 块在前、text 块在后，同桌面 buildPromptBlocks）。
    func prompt(chatId: String, text: String, images: [PromptImage], promptId: String) async throws
    func cancel(chatId: String) async throws
    func setMode(chatId: String, modeId: String) async throws
    func setModel(chatId: String, modelId: String) async throws
    /// ACP Session Config Options（`POST …/config {configId,value}`）。
    func setConfigOption(chatId: String, configId: String, value: String) async throws
    func respondPermission(chatId: String, requestKey: String, optionId: String?) async throws
    func respondElicitation(chatId: String, requestKey: String, response: JSONValue) async throws
    func stop(chatId: String) async throws
    /// 打开事件流（afterSeq 续传）。流结束 = 连接关闭，最后一帧为 `.closed`。
    func openStream(chatId: String, afterSeq: Int) async -> AsyncStream<AcpFrame>
    /// 换引擎（`POST /api/acp/handoff`）：在同一目录用目标引擎新建对话，回交接摘要（dryRun 只取预览）。
    func handoff(sourceChatId: String, targetEngineId: String, items: [JSONValue], dryRun: Bool) async throws -> ChatHandoffResult
    /// 带交接摘要的 prompt：摘要作为第一个 text 块，其后同普通 prompt（桌面 submitReservedPrompt）。
    func prompt(chatId: String, text: String, images: [PromptImage], promptId: String, context: String) async throws
}

extension AcpService {
    /// 默认实现：不支持运行配置的服务。
    func create(engineId: String, cwd: String, launchProfileId: String?) async throws -> AcpChatSnapshot {
        try await create(engineId: engineId, cwd: cwd, resumeAcpSessionId: nil)
    }

    /// 默认实现：不支持图片的服务（Bot 通讯录转发）只接纯文本，带图明确报错而不是丢图。
    func prompt(chatId: String, text: String, images: [PromptImage], promptId: String) async throws {
        guard images.isEmpty else { throw AcpError.other("这个对话不支持发送图片") }
        try await prompt(chatId: chatId, text: text, promptId: promptId)
    }

    /// 默认实现：不支持换引擎的服务（Bot 通讯录转发）。
    func handoff(sourceChatId: String, targetEngineId: String, items: [JSONValue], dryRun: Bool) async throws -> ChatHandoffResult {
        throw AcpError.other("这个对话不支持切换引擎")
    }

    func prompt(chatId: String, text: String, images: [PromptImage], promptId: String, context: String) async throws {
        throw AcpError.other("这个对话不支持上下文交接")
    }
}

/// ACP 相关错误：503 电脑端未运行、403 只读，其余沿用 APIError。
enum AcpError: LocalizedError, Sendable, Equatable {
    case hostUnavailable
    case readOnly(String)
    /// 未单独映射的 HTTP 状态（404 = 电脑端版本没有 `/api/acp/*`）。按状态码匹配，不比对文案。
    case http(status: Int, message: String)
    case other(String)

    var status: Int? { if case .http(let status, _) = self { status } else { nil } }

    var errorDescription: String? {
        switch self {
        case .hostUnavailable: "电脑端 CC-Panes 未运行"
        case .readOnly(let m): m.isEmpty ? "远程只读模式，无法操作对话" : m
        case .http(let status, let m): m.isEmpty ? "HTTP \(status)" : m
        case .other(let m): m
        }
    }

    /// 由 HTTP 状态 + 错误体映射。错误体按 `{code,message}` 或 `{error}` 宽松解析。
    static func from(status: Int, body: Data) -> AcpError {
        let obj = try? JSONDecoder().decode(JSONValue.self, from: body)
        let code = obj?["code"]?.string ?? obj?["error"]?.string
        let message = obj?["message"]?.string ?? ""
        if status == 503 || code == "ACP_HOST_UNAVAILABLE" { return .hostUnavailable }
        if status == 403 || code == "READ_ONLY" { return .readOnly(message) }
        return .http(status: status, message: message)
    }
}

/// 调试开关：`-acpMock YES` 启用进程内 mock。
enum AcpEnvironment {
    @MainActor
    static func service(api: APIClient, defaults: UserDefaults = .standard) -> any AcpService {
        if defaults.bool(forKey: "acpMock") { return MockAcpService.shared }
        return live(api: api)
    }

    /// 某台电脑的真实对话后端；演示电脑（`DemoMode`）落到进程内剧本，不建 WebSocket。
    static func live(api: APIClient) -> any AcpService {
        DemoMode.isDemo(api.baseURL) ? MockAcpService.demo : AcpClient(api: api)
    }
}
