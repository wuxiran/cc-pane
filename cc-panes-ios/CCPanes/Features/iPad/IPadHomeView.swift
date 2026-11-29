import SwiftUI

/// iPad 宽窗口首页：三栏 `NavigationSplitView`。
/// - 侧栏：分区（对话 / 通讯录 / 终端 / 工作区 / 本机会话 / 搜索，带角标）+ 电脑（多电脑在线状态）+ 连接状态条；
/// - 中栏：所选分区的列表（直接复用 iPhone 各 tab 视图，打开动作经 `DeckOpener` 交给右侧）；
/// - 详情：窗格组（1~4 格终端 / 对话同屏，见 `DeckView`）。
///
/// 为什么不用 `TabView(.sidebarAdaptable)`：它在 iPadOS 26 上也是原生 Liquid Glass 侧栏，但只给「侧栏 + 单内容」两栏，
/// 内容区仍是 iPhone 的推栈导航，做不了「列表常驻 + 详情多窗格」。`NavigationSplitView` 在 iOS 26 下侧栏同样是系统
/// 浮动玻璃样式，且原生支持三栏折叠 / 竖屏自动收起侧栏，更贴近 iPadOS 上 Mail / Notes 这类分栏 App。
/// 状态（分区 + 窗格）每个窗口一份，经 SceneStorage 随窗口恢复。
struct IPadHomeView: View {
    let hub: ConnectionHub
    let router: HomeRouter
    let status: HomeStatusContext
    @SceneStorage("ipad.shell") private var storedShell = ""
    @State private var shell = IPadShellState()
    @State private var restored = false
    @State private var columns: NavigationSplitViewVisibility = .all
    @State private var landscape = true

    var body: some View {
        NavigationSplitView(columnVisibility: $columns) {
            IPadSidebar(hub: hub, selection: sectionBinding, status: status)
                .navigationSplitViewColumnWidth(min: 220, ideal: 250, max: 300)
        } content: {
            contentColumn
                .environment(\.deckOpener, opener)
                .environment(\.searchFocusRequest, shell.searchFocusRequest)
                .navigationSplitViewColumnWidth(min: 320, ideal: 380, max: 480)
        } detail: {
            DeckView(hub: hub, deck: $shell.deck)
        }
        .navigationSplitViewStyle(.balanced)
        // 横屏三栏全开；竖屏默认收起侧栏（左上角按钮 / 左滑可呼出），给窗格留宽度
        .onGeometryChange(for: Bool.self) { $0.size.width > $0.size.height } action: { isLandscape in
            landscape = isLandscape
            columns = Self.columns(landscape: isLandscape, panes: shell.deck.panes.count)
        }
        .onChange(of: shell.deck.panes.count) { _, count in
            let next = Self.columns(landscape: landscape, panes: count)
            if next != columns { withAnimation(.snappy) { columns = next } }
        }
        .focusedSceneValue(\.ipadCommands, IPadCommandSink(perform: { perform($0) },
                                                           canPerform: { shell.canPerform($0) }))
        .sheet(isPresented: $shell.showNewChat) {
            NewChatSheet(hub: hub) { route in
                shell.showNewChat = false
                shell.deck.open(DeckItem(chat: route))
            }
        }
        .onAppear(perform: restore)
        .onChange(of: shell) { _, next in if restored { storedShell = next.encoded } }
        .onChange(of: shell.section) { _, section in
            if router.tab != section.homeTab { router.tab = section.homeTab }
        }
        .onChange(of: router.tab) { _, tab in shell.section = IPadSection.from(tab, current: shell.section) }
        #if DEBUG
        .task { await applyDebugDeck() }
        #endif
    }

    /// 横屏三栏全开；竖屏单格收起侧栏；竖屏多格连中栏也收起，把宽度全给窗格（侧栏按钮仍可拉出）。
    static func columns(landscape: Bool, panes: Int) -> NavigationSplitViewVisibility {
        if landscape { return .all }
        return panes > 1 ? .detailOnly : .doubleColumn
    }

    private var sectionBinding: Binding<IPadSection?> {
        Binding(get: { shell.section }, set: { if let next = $0 { shell.section = next } })
    }

    @ViewBuilder private var contentColumn: some View {
        switch shell.section {
        case .chat: ChatTabView(hub: hub)
        case .contacts: ContactsTabView(hub: hub)
        case .terminal: MirrorTabView(hub: hub)
        case .workspace: WorkspaceTabView(hub: hub)
        case .local: IPadLocalChatsView { shell.showNewChat = true }
        case .search: SearchTabView(hub: hub)
        }
    }

    private var opener: DeckOpener {
        DeckOpener(open: { shell.deck.open($0) },
                   openInNewPane: { shell.deck.openInNewPane($0) },
                   mirror: { shell.deck.mirror($0) })
    }

    private func perform(_ command: IPadCommand) {
        withAnimation(.snappy(duration: 0.25)) { shell.perform(command) }
    }

    /// 首次出现：调试启动参数 / 路由 > 窗口恢复 > 默认。
    private func restore() {
        guard !restored else { return }
        defer { restored = true }
        // onGeometryChange 首次不一定回调：按窗口当前比例先定一次栏数
        if let bounds = UIApplication.shared.connectedScenes.compactMap({ $0 as? UIWindowScene }).first?.coordinateSpace.bounds {
            landscape = bounds.width > bounds.height
            columns = Self.columns(landscape: landscape, panes: shell.deck.panes.count)
        }
        let defaults = UserDefaults.standard
        let launchRouted = defaults.string(forKey: "initialTab") != nil || router.pending != nil
            || defaults.string(forKey: "openSession") != nil || defaults.string(forKey: "openChat") != nil
        if !launchRouted, let saved = IPadShellState.decode(storedShell) {
            shell = saved
            router.tab = saved.section.homeTab
        } else {
            shell.section = IPadSection.from(router.tab, current: .chat)
        }
        #if DEBUG
        if let raw = defaults.string(forKey: "ipadSection"), let section = IPadSection(rawValue: raw) {
            shell.section = section
        }
        #endif
    }

    #if DEBUG
    /// 调试 / 截图：`-ipadDeck t:<sessionId>,c:<chatId>,b:<电脑id/botId>,l:latest` 依次放进窗格；
    /// `-ipadMirror <layoutId>` 等镜像数据到了后按该桌面布局分屏；`-ipadFocus <n>` 获焦第 n 格（1-based）。
    private func applyDebugDeck() async {
        let defaults = UserDefaults.standard
        // `-orientation landscape|portrait`：无界面模拟器截横屏用
        if let raw = defaults.string(forKey: "orientation"),
           let scene = UIApplication.shared.connectedScenes.compactMap({ $0 as? UIWindowScene }).first {
            let mask: UIInterfaceOrientationMask = raw == "landscape" ? .landscapeRight : .portrait
            scene.requestGeometryUpdate(.iOS(interfaceOrientations: mask))
        }
        if let raw = defaults.string(forKey: "ipadDeck") {
            var deck = DeckState()
            for token in raw.split(separator: ",") {
                let parts = token.split(separator: ":", maxSplits: 1).map(String.init)
                guard parts.count == 2, let item = debugItem(kind: parts[0], id: parts[1]) else { continue }
                deck.openInNewPane(item)
            }
            shell.deck = deck
        }
        if let layoutId = defaults.string(forKey: "ipadMirror") {
            for _ in 0..<60 {
                let group = hub.links.compactMap(\.mirror).flatMap(\.state.groups).first { $0.layoutId == layoutId }
                if let group {
                    var tagged = group
                    tagged.computerId = hub.links.first { $0.mirror?.state.groups.contains(group) == true }?.id ?? ""
                    shell.deck.mirror(tagged)
                    break
                }
                try? await Task.sleep(for: .milliseconds(500))
            }
        }
        let focus = defaults.integer(forKey: "ipadFocus")
        if focus > 0 { shell.deck.focus(focus - 1) }
    }

    private func debugItem(kind: String, id: String) -> DeckItem? {
        switch kind {
        case "t": return DeckItem(kind: .terminal, targetId: id, title: id)
        case "c": return DeckItem(kind: .chat, targetId: id, title: "对话", engineId: "claude")
        case "b": return .bot(id)
        case "l":
            let chats = LocalEnvironment.shared.chats
            guard let chat = chats.chat(id) ?? (id == "latest" ? chats.chats.first : nil) else { return nil }
            return DeckItem(chat: LocalEnvironment.route(chat))
        default: return nil
        }
    }
    #endif
}

/// 「本机会话」分区的中栏：手机直连模型的对话（docs/112 §6），点按在右侧窗格打开。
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
                            Button("在新窗格打开", systemImage: "rectangle.split.2x1") {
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
                        Label("还没有本机对话", systemImage: "iphone")
                    } description: {
                        Text("本机对话直接在这台 iPad 上调用模型 API，不经过电脑")
                    } actions: {
                        Button("新建对话", action: onNew)
                    }
                }
            }
            .navigationTitle("本机会话")
            .homeTabChrome()
            .toolbar {
                ToolbarItem(placement: .topBarTrailing) {
                    Button("新建对话", systemImage: "square.and.pencil", action: onNew)
                }
            }
        }
    }
}
