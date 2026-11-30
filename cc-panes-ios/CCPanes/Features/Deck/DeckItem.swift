import Foundation

// iPad 工作台里一个标签承载的东西（终端会话 / 远程或本机对话 / Bot 对话），也是「会话」窗口的 value。

/// 窗格里放的东西：终端会话 / 远程或本机对话 / Bot 对话。可编码（SceneStorage、`openWindow(value:)` 用）。
struct DeckItem: Hashable, Codable, Sendable, Identifiable {
    enum Kind: String, Codable, Sendable { case terminal, chat, bot }

    var kind: Kind
    /// terminal = sessionId；chat = chatId；bot = `电脑id/botId`。
    var targetId: String
    var title: String
    /// 所在电脑（空 = 打开时按会话 / 对话反查）。
    var computerId: String = ""
    var engineId: String = ""

    var id: String { "\(kind.rawValue):\(computerId):\(targetId)" }

    /// 同一目标只开一格（两格接同一会话会建两条 WS、两份输入）。电脑 id 为空时只比目标。
    func sameTarget(as other: DeckItem) -> Bool {
        kind == other.kind && targetId == other.targetId
            && (computerId.isEmpty || other.computerId.isEmpty || computerId == other.computerId)
    }

    init(kind: Kind, targetId: String, title: String, computerId: String = "", engineId: String = "") {
        self.kind = kind
        self.targetId = targetId
        self.title = title
        self.computerId = computerId
        self.engineId = engineId
    }

    init(terminal route: TerminalRoute) {
        self.init(kind: .terminal, targetId: route.sessionId, title: route.title, computerId: route.computerId)
    }

    init(chat route: ChatRoute) {
        self.init(kind: .chat, targetId: route.chatId, title: route.title, computerId: route.computerId,
                  engineId: route.engineId)
    }

    static func bot(_ id: String, title: String = "Bot") -> DeckItem {
        DeckItem(kind: .bot, targetId: id, title: title)
    }

    var terminalRoute: TerminalRoute { TerminalRoute(sessionId: targetId, title: title, computerId: computerId) }
    var chatRoute: ChatRoute { ChatRoute(chatId: targetId, title: title, engineId: engineId, computerId: computerId) }

    var symbol: String {
        switch kind {
        case .terminal: "apple.terminal"
        case .chat: computerId == LocalChatListItem.computerId ? BuildTarget.deviceSymbol : "bubble.left.and.bubble.right"
        case .bot: "person.crop.circle"
        }
    }
}
