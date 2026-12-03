import Foundation

/// 镜像卡的去处：终端卡接终端 WS，Agent 对话卡打开同一个 chatId 的 ChatScreen（与「对话」tab 同一套）。
/// 所有点卡入口（终端 tab、iPad 窗格、工作区启动 sheet、统一搜索）都走这里，避免对话卡被当成 PTY 打开。
extension MirrorCard {
    func terminalRoute(computerId: String) -> TerminalRoute {
        TerminalRoute(sessionId: sessionId, title: displayTitle, computerId: computerId, meta: shareMeta)
    }

    /// 复制用的会话信息：标签 id（CCP ID）、续接 id、CLI、项目。
    var shareMeta: SessionShareMeta {
        SessionShareMeta(tabId: tab?.tabId, resumeId: tab?.resumeId, cliTool: nonEmpty(cliTool),
                         cwd: nonEmpty(projectPath), projectPath: nonEmpty(projectPath),
                         workspaceName: workspaceName ?? tab?.workspaceName)
    }

    /// Agent 对话卡的路由；终端卡为 nil。
    func chatRoute(computerId: String) -> ChatRoute? {
        guard let chat else { return nil }
        return ChatRoute(chatId: chat.chatId, title: displayTitle, engineId: chat.engineId ?? "",
                         computerId: computerId)
    }

    func deckItem(computerId: String) -> DeckItem {
        if let route = chatRoute(computerId: computerId) { return DeckItem(chat: route) }
        return DeckItem(terminal: terminalRoute(computerId: computerId))
    }

    /// 跨 tab 跳转（统一搜索）：对话卡去「对话」tab，终端卡去「终端」tab。
    func destination(computerId: String) -> HomeDestination {
        if let route = chatRoute(computerId: computerId) { return .chat(route) }
        return .terminal(terminalRoute(computerId: computerId))
    }
}

/// 「终端」tab 本栏导航（iPhone）：终端页或对话页。
enum MirrorRoute: Hashable {
    case terminal(TerminalRoute)
    case chat(ChatRoute)

    init(_ card: MirrorCard, computerId: String) {
        if let route = card.chatRoute(computerId: computerId) {
            self = .chat(route)
        } else {
            self = .terminal(card.terminalRoute(computerId: computerId))
        }
    }

    var deckItem: DeckItem {
        switch self {
        case .terminal(let route): DeckItem(terminal: route)
        case .chat(let route): DeckItem(chat: route)
        }
    }
}
