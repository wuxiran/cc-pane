import Foundation

/// 换引擎「上下文交接」：`POST /api/acp/handoff`（契约见 cc-panes-web `routes/acp_handoff.rs`）。
///
/// 与桌面 `switchChatEngine` 同语义：对话里选另一个 ACP 引擎（任意 → 任意）即自动交接——
/// 电脑端在同一目录用新引擎开对话，并按固定规则生成摘要（最近轮次 + 首个提问 + 改动文件，
/// 12k 字符封顶）。客户端只负责上传手里的对话条目（桌面转写同形），并把摘要挂到
/// **用户在新对话里的下一条消息**前面发出（桌面同款，见 `ChatHandoffStore`）。
enum ChatHandoff {
    /// 交接上下文块的固定开头：首条消息里这一块不当用户气泡渲染。
    static let contextPrefix = "<handoff_context>"
    /// 最多上传的条目数（保留第一个提问 + 最近的条目；摘要本身只取最近若干轮）。
    static let maxItems = 400
    /// 单条正文上传上限（电脑端单条只取 2000 字，留余量即可）。
    static let maxTextChars = 6_000
    static let outdatedMessage = "电脑端 CC-Panes 版本过旧，不支持在手机上切换引擎，请升级电脑端后再试"

    static func isContext(_ text: String) -> Bool {
        text.drop(while: { $0.isWhitespace }).hasPrefix(contextPrefix)
    }

    /// 可切换到的引擎：可用、不是当前引擎（同桌面 `handoffTargets`）。
    static func targets(_ engines: [AcpEngineInfo], current: String) -> [AcpEngineInfo] {
        engines.filter { $0.available && $0.id != current }
    }

    /// Bot 对话的引擎由 Bot 配置决定，不在对话里切。
    static func supports(chatId: String) -> Bool { !chatId.hasPrefix("bot-") }

    // MARK: - 请求

    /// 渲染层条目 → 桌面转写同形（`user` / `assistant` / `tool_call`）。
    /// 发送失败的气泡、子 agent 输出、思考、通知不上传；diff 只报「改了哪个文件」，正文省略。
    static func transcriptItems(_ items: [ChatItem]) -> [JSONValue] {
        let converted = items.compactMap(convert)
        guard converted.count > maxItems else { return converted }
        // 太长：保留第一个用户提问（任务起点）+ 最近的条目。
        let firstUser = converted.firstIndex { $0["type"]?.string == "user" }
        let tail = Array(converted.suffix(maxItems - 1))
        guard let firstUser, firstUser < converted.count - tail.count else { return Array(converted.suffix(maxItems)) }
        return [converted[firstUser]] + tail
    }

    private static func convert(_ item: ChatItem) -> JSONValue? {
        switch item.kind {
        case .user(let text):
            guard item.promptError == nil else { return nil }
            return message("user", text)
        case .assistant(let text):
            guard item.parentToolCallId == nil else { return nil }
            return message("assistant", text)
        case .toolCall(let call):
            return toolCall(call)
        default:
            return nil
        }
    }

    private static func message(_ type: String, _ text: String) -> JSONValue? {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, !isContext(trimmed) else { return nil }
        return .object(["type": .string(type), "text": .string(String(trimmed.prefix(maxTextChars)))])
    }

    private static func toolCall(_ call: AcpToolCall) -> JSONValue? {
        guard call.status == "completed" else { return nil }
        let diffs: [JSONValue] = call.content.compactMap { block in
            guard block["type"]?.string == "diff", let path = block["path"]?.string, !path.isEmpty,
                  let new = block["newText"]?.string, block["oldText"]?.string != new else { return nil }
            return .object(["type": .string("diff"), "path": .string(path), "oldText": .null, "newText": .string("")])
        }
        let locations = call.locations.map { JSONValue.object(["path": .string(stripLine($0))]) }
        guard !diffs.isEmpty || !locations.isEmpty else { return nil }
        var body: [String: JSONValue] = ["status": .string("completed"), "content": .array(diffs),
                                         "locations": .array(locations)]
        if let kind = call.kind { body["kind"] = .string(kind) }
        return .object(["type": .string("tool_call"), "call": .object(body)])
    }

    /// AcpToolCall.locations 是「path:line」展示串：去掉行号还原路径。
    static func stripLine(_ location: String) -> String {
        guard let colon = location.lastIndex(of: ":") else { return location }
        let suffix = location[location.index(after: colon)...]
        guard !suffix.isEmpty, suffix.allSatisfy(\.isNumber) else { return location }
        return String(location[..<colon])
    }

    static func requestBody(sourceChatId: String, targetEngineId: String, items: [JSONValue],
                            prompt: String? = nil, dryRun: Bool = false) -> JSONValue {
        var body: [String: JSONValue] = ["sourceChatId": .string(sourceChatId), "targetEngineId": .string(targetEngineId),
                                         "items": .array(items), "dryRun": .bool(dryRun)]
        let instruction = prompt?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        if !instruction.isEmpty { body["prompt"] = .string(instruction) }
        return .object(body)
    }

    // MARK: - 错误

    /// HTTP 错误 → 用户可读的错误。没有这条路由的旧电脑端回 404（落进 `/api/acp/*` 白名单之外）。
    static func error(status: Int, body: Data) -> AcpError {
        let obj = try? JSONDecoder().decode(JSONValue.self, from: body)
        let code = obj?["code"]?.string ?? ""
        switch code {
        case "HANDOFF_SOURCE_NOT_FOUND": return .other("原对话已不在电脑端运行，无法接续")
        case "HANDOFF_SAME_ENGINE": return .other("这个对话已经在用这个引擎了")
        case "HANDOFF_ENGINE_UNAVAILABLE": return .other("电脑端这个引擎不可用（请在电脑上安装并登录对应 CLI）")
        default: break
        }
        if status == 404 || status == 405 { return .other(outdatedMessage) }
        return AcpError.from(status: status, body: body)
    }
}

/// 摘要预览（带了什么）。
struct ChatHandoffPreview: Decodable, Equatable, Sendable {
    var fromLabel: String
    var toLabel: String
    var userMessages: Int
    var assistantMessages: Int
    var omittedMessages: Int
    var fileCount: Int
    var files: [String]
    var contextChars: Int
    var firstUserMessage: String?
    var lastAssistantMessage: String?
}

struct ChatHandoffResult: Decodable, Equatable, Sendable {
    var dryRun: Bool
    var targetEngineId: String
    var cwd: String
    /// 「引擎 · 模型」。
    var fromLabel: String
    var toLabel: String
    /// 没有可交接的正文时为 nil（照样换引擎）。
    var preview: ChatHandoffPreview?
    var context: String?
    /// 新建的对话（dryRun 时为 nil）。
    var chatId: String?
    /// 调用方带了 prompt 时：是否已随摘要发出。
    var promptSent: Bool
    var promptError: String?

    private enum CodingKeys: String, CodingKey {
        case dryRun, targetEngineId, cwd, fromLabel, toLabel, preview, context, chat, promptSent, promptError
    }

    init(dryRun: Bool = false, targetEngineId: String, cwd: String, fromLabel: String, toLabel: String,
         preview: ChatHandoffPreview? = nil, context: String? = nil, chatId: String? = nil,
         promptSent: Bool = false, promptError: String? = nil) {
        self.dryRun = dryRun
        self.targetEngineId = targetEngineId
        self.cwd = cwd
        self.fromLabel = fromLabel
        self.toLabel = toLabel
        self.preview = preview
        self.context = context
        self.chatId = chatId
        self.promptSent = promptSent
        self.promptError = promptError
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        dryRun = try c.decodeIfPresent(Bool.self, forKey: .dryRun) ?? false
        targetEngineId = try c.decode(String.self, forKey: .targetEngineId)
        cwd = try c.decode(String.self, forKey: .cwd)
        fromLabel = try c.decodeIfPresent(String.self, forKey: .fromLabel) ?? ""
        toLabel = try c.decodeIfPresent(String.self, forKey: .toLabel) ?? targetEngineId
        preview = try c.decodeIfPresent(ChatHandoffPreview.self, forKey: .preview)
        context = try c.decodeIfPresent(String.self, forKey: .context)
        chatId = try c.decodeIfPresent(JSONValue.self, forKey: .chat)?["snapshot"]?["chatId"]?.string
        promptSent = try c.decodeIfPresent(Bool.self, forKey: .promptSent) ?? false
        promptError = try c.decodeIfPresent(String.self, forKey: .promptError)
    }
}

/// 换引擎后还没发出去的交接：新对话里用户的下一条消息发出时把 `context` 挂在前面（桌面同款），
/// 发出后清掉。按 chatId 存进 UserDefaults，切后台 / 重启 App 也不丢；7 天未用自动过期。
struct PendingHandoff: Codable, Equatable, Sendable {
    var context: String?
    var fromLabel: String
    var toLabel: String
    /// 原对话：横幅「回到原对话」用。
    var sourceChatId: String
    var sourceEngineId: String
    var sourceTitle: String
    var createdAt: Date
}

@MainActor
final class ChatHandoffStore {
    static let shared = ChatHandoffStore()
    private static let key = "ccpanes.chatHandoff.pending"
    private static let ttl: TimeInterval = 7 * 86_400
    private let defaults: UserDefaults
    private var records: [String: PendingHandoff]

    init(defaults: UserDefaults = .standard, now: Date = Date()) {
        self.defaults = defaults
        let stored = defaults.data(forKey: Self.key)
            .flatMap { try? JSONDecoder().decode([String: PendingHandoff].self, from: $0) } ?? [:]
        records = stored.filter { now.timeIntervalSince($0.value.createdAt) < Self.ttl }
    }

    func pending(_ chatId: String) -> PendingHandoff? { records[chatId] }

    func set(_ record: PendingHandoff, for chatId: String) {
        records[chatId] = record
        save()
    }

    func clear(_ chatId: String) {
        guard records.removeValue(forKey: chatId) != nil else { return }
        save()
    }

    private func save() {
        defaults.set(try? JSONEncoder().encode(records), forKey: Self.key)
    }
}
