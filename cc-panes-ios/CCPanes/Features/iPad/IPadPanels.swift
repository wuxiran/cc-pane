import SwiftUI

/// iPad 工作台的低频入口：从侧栏底部菜单 / 命令面板弹出的面板（复用 iPhone 的各 tab 视图）。
/// 面板里点开的会话经 `deckOpener` 进工作台的标签，面板随之收起。
enum IPadPanel: String, Identifiable, CaseIterable {
    case chats, contacts, local

    var id: String { rawValue }

    var title: String {
        switch self {
        case .chats: "Agent 对话"
        case .contacts: "通讯录 / Bot"
        case .local: "本机会话"
        }
    }

    var symbol: String {
        switch self {
        case .chats: "bubble.left.and.bubble.right"
        case .contacts: "person.2"
        case .local: BuildTarget.deviceSymbol
        }
    }

    /// 面板打开期间按哪个 tab 刷新数据（ConnectionHub 的可见 tab）。
    var homeTab: HomeTab {
        switch self {
        case .chats, .local: .chat
        case .contacts: .contacts
        }
    }
}

struct IPadPanelSheet: View {
    let panel: IPadPanel
    let hub: ConnectionHub
    let opener: DeckOpener
    let onNewChat: () -> Void

    var body: some View {
        Group {
            switch panel {
            case .chats: ChatTabView(hub: hub)
            case .contacts: ContactsTabView(hub: hub)
            case .local: IPadLocalChatsView(onNew: onNewChat)
            }
        }
        .environment(\.deckOpener, opener)
        .presentationSizing(.page)
    }
}

/// 「本机会话」面板：手机直连模型的对话（docs/112 §6），点按在工作台打开。
struct IPadLocalChatsView: View {
    var onNew: () -> Void
    @Environment(\.deckOpener) private var opener
    private let local = LocalEnvironment.shared

    var body: some View {
        NavigationStack {
            List {
                ForEach(local.chats.listItems) { item in
                    let route = ChatRoute(chatId: item.id, title: item.title, engineId: "local",
                                          computerId: LocalChatListItem.computerId)
                    Button { opener?.open(DeckItem(chat: route)) } label: { LocalChatRow(item: item) }
                        .tint(.primary)
                        .contextMenu {
                            Button("在旁边的分屏打开", systemImage: "rectangle.split.2x1") {
                                opener?.openInNewPane(DeckItem(chat: route))
                            }
                            Button("删除", systemImage: "trash", role: .destructive) { local.chats.delete(item.id) }
                        }
                        .swipeActions {
                            Button("删除", role: .destructive) { local.chats.delete(item.id) }
                        }
                }
            }
            .listStyle(.insetGrouped)
            .overlay {
                if local.chats.chats.isEmpty {
                    ContentUnavailableView {
                        Label("还没有本机对话", systemImage: BuildTarget.deviceSymbol)
                    } description: {
                        Text("本机对话直接在这台 iPad 上调用模型 API，不经过电脑")
                    } actions: {
                        Button("新建对话", action: onNew)
                    }
                }
            }
            .navigationTitle("本机会话")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .topBarTrailing) {
                    Button("新建对话", systemImage: "square.and.pencil", action: onNew)
                }
            }
        }
    }
}
