import SwiftUI

/// 一个窗格里的内容：终端镜像 / 远程对话 / 本机对话 / Bot 对话。复用 iPhone 的 TerminalScreen / ChatScreen 等页面，
/// iPad 工作台的每个分屏各包一个 NavigationStack（紧凑导航栏，见 `WorkbenchGrid`）；单独的会话窗口由 `SessionWindowRoot` 包。
struct DeckPaneContent: View {
    let item: DeckItem
    let hub: ConnectionHub
    /// 终端：每次 +1 让它接住键盘（窗格获焦时）。
    var focusRequest = 0
    /// 终端：接住键盘后回报消费的请求序号。
    var onFocusConsumed: ((Int) -> Void)?
    /// 终端：被点到（设为获焦窗格）。
    var onTouch: (() -> Void)?
    /// 目标已不存在（本机对话被删）时清掉窗格。
    var onGone: () -> Void = {}

    var body: some View {
        switch item.kind {
        case .terminal: terminal
        case .chat: chat
        case .bot: bot
        }
    }

    @ViewBuilder private var terminal: some View {
        if let link = terminalLink, let api = link.api {
            TerminalScreen(sessionId: item.targetId, title: item.title, api: api, canWrite: link.canWrite,
                           focusRequest: focusRequest, onFocusConsumed: onFocusConsumed, onTouch: onTouch)
        } else {
            waiting("正在连接电脑…")
        }
    }

    @ViewBuilder private var chat: some View {
        let route = item.chatRoute
        if LocalEnvironment.isLocal(route) {
            LocalChatScreen(chatId: item.targetId, env: LocalEnvironment.shared, onDeleted: onGone)
        } else if let link = chatLink, let chats = link.chats {
            ChatScreen(route: ChatRoute(chatId: route.chatId, title: route.title, engineId: route.engineId,
                                        computerId: link.id),
                       service: chats.service, canWrite: link.canWrite,
                       desktopTabExists: link.hasDesktopChatTab(route.chatId))
        } else {
            waiting("正在连接电脑…")
        }
    }

    @ViewBuilder private var bot: some View {
        let model = hub.contacts
        if let contact = model.contact(item.targetId) {
            BotChatContainer(contact: contact, model: model, canWrite: hub.link(contact.nodeId)?.canWrite ?? true) {
                // Bot 详情在中栏的通讯录里看
                router?.open(.contact(contact.id, detail: true))
            }
        } else if model.loaded {
            ContentUnavailableView("找不到这个 Bot", systemImage: "person.crop.circle.badge.questionmark",
                                   description: Text("它可能已被删除，或所在电脑已离线"))
        } else {
            waiting("正在加载通讯录…")
        }
    }

    @Environment(HomeRouter.self) private var router: HomeRouter?

    private func waiting(_ text: String) -> some View {
        ProgressView(text)
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .navigationTitle(item.title)
            .navigationBarTitleDisplayMode(.inline)
    }

    /// 会话所在电脑：路由带了就用；没带（调试 / 搜索结果）按镜像里的会话反查。
    private var terminalLink: ComputerLink? {
        if !item.computerId.isEmpty { return hub.link(item.computerId) }
        return hub.links.first { link in
            link.mirror?.state.groups.contains { $0.cards.contains { $0.sessionId == item.targetId } } == true
        } ?? hub.links.first(where: \.status.isOnline)
    }

    private var chatLink: ComputerLink? {
        if !item.computerId.isEmpty { return hub.link(item.computerId) }
        return hub.links.first { $0.chats?.chats.contains { $0.chatId == item.targetId } == true }
            ?? hub.links.first { $0.status.isOnline && !$0.chatsUnsupported }
    }
}

/// 「会话」窗口（`openWindow(id: session, value: DeckItem)`）：单独一个终端 / 对话，与主窗口共用连接。
struct SessionWindowRoot: View {
    let item: DeckItem?
    @Environment(AppModel.self) private var model
    @State private var router = HomeRouter()
    @State private var sceneId = UUID()

    var body: some View {
        Group {
            if let item {
                NavigationStack {
                    DeckPaneContent(item: item, hub: model.hub)
                }
            } else {
                ContentUnavailableView("没有要显示的会话", systemImage: "rectangle.dashed")
            }
        }
        .environment(router)
        .environment(model.hub.marks)
        .task { await model.hub.run(scene: sceneId) }
        .onAppear {
            let tab: HomeTab = item?.kind == .terminal ? .terminal : item?.kind == .bot ? .contacts : .chat
            model.hub.setVisible(tab, scene: sceneId)
        }
    }
}
