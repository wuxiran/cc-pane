import SwiftUI

// 工作台视图共用的查询：标签标题 / 运行状态（跨电脑查镜像与活对话列表）。

extension ConnectionHub {
    /// 标签对应的镜像卡（终端会话 / 桌面布局里的 Agent 对话）。
    func card(for item: DeckItem) -> MirrorCard? {
        for link in links where item.computerId.isEmpty || link.id == item.computerId {
            for group in link.mirror?.state.groups ?? [] {
                if let card = group.cards.first(where: { $0.sessionId == item.targetId }) { return card }
            }
        }
        return nil
    }

    /// 活对话列表里的这个对话。
    func chatSummary(for item: DeckItem) -> AcpChatSummary? {
        guard item.kind == .chat else { return nil }
        for link in links where item.computerId.isEmpty || link.id == item.computerId {
            if let chat = link.chats?.chats.first(where: { $0.chatId == item.targetId }) { return chat }
        }
        return nil
    }

    /// 运行状态（标签上的状态点）；查不到（本机对话 / Bot / 刚启动）为 nil。
    func phase(for item: DeckItem) -> SessionPhase? {
        if let card = card(for: item) { return card.phase }
        if let chat = chatSummary(for: item) {
            let mirror = MirrorChat(chatId: chat.chatId, engineId: chat.engineId, liveness: .live, status: chat.status,
                                    pendingPermissions: chat.pendingPermissions ?? 0)
            return SessionPhase(chatSessionInfo(mirror, updatedAt: chat.updatedAt))
        }
        return nil
    }

    /// 标签标题：Bot 用通讯录里的名字，活对话用服务端标题，其余用打开时的标题。
    func title(for item: DeckItem) -> String {
        switch item.kind {
        case .bot: return contacts.contact(item.targetId)?.name ?? item.title
        case .chat: return chatSummary(for: item)?.displayTitle ?? item.title
        case .terminal: return card(for: item)?.displayTitle ?? item.title
        }
    }

    /// 标签标题：iPad 上手动重命名过就用它，否则同 `title(for: DeckItem)`。
    func title(for tab: WorkbenchTab) -> String { tab.customTitle ?? title(for: tab.item) }

    /// 工作目录（复制用）：终端取镜像卡的项目路径，对话取对话 cwd；查不到为 nil。
    func workingDirectory(for item: DeckItem) -> String? {
        let path = item.kind == .chat ? chatSummary(for: item)?.cwd : card(for: item)?.projectPath
        guard let path, !path.isEmpty else { return nil }
        return path
    }

    /// 图标：终端用 CLI 徽标的符号，对话用引擎 / 本机 / Bot 符号。
    func symbol(for item: DeckItem) -> String {
        if item.kind == .terminal { return CLIGlyph.symbol(card(for: item)?.cliTool) }
        return item.symbol
    }
}

/// 状态点（无状态时留空位，标签宽度不跳）。
struct WorkbenchPhaseDot: View {
    let phase: SessionPhase?

    var body: some View {
        if let phase {
            PhaseDot(phase: phase, size: 7)
                .accessibilityLabel(phase.label)
        }
    }
}
