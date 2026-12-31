import SwiftUI

/// iPad 宽窗口首页：桌面式工作台。
/// - 左：侧栏树「工作空间 → 项目 → 会话」（可收起：⌘\ / 侧栏按钮 / 左边缘右滑），底部是电脑状态与低频入口；
/// - 右：布局条（电脑上的布局，可收起到活动栏，`LayoutTopBar`）+ 会话标签栏（关闭 / 新建 / 分屏 1·2·4）
///   + 分屏主区（每格一个会话，可切「对话 / 终端」）。
/// - ⌘K 命令面板、⌘T 新建、⌘W 关闭标签、⌘[ / ⌘] 切分屏、⌘1…⌘9 切标签（`IPadCommands`）。
/// 标签与分屏每个窗口一份，经 SceneStorage 随窗口恢复（一次性请求不持久化）。
struct IPadHomeView: View {
    let hub: ConnectionHub
    let router: HomeRouter
    let status: HomeStatusContext
    @SceneStorage("ipad.workbench") private var stored = ""
    /// 侧栏面板宽度（拖分隔线调整，随窗口恢复）。
    @SceneStorage("ipad.sidebar.width") private var sidebarWidth = Double(SidebarWidth.defaultWidth)
    @State private var windowWidth: CGFloat = 0
    @State private var bench = WorkbenchState()
    @State private var restored = false
    @State private var palette: CommandPalette.Mode?
    @State private var panel: IPadPanel?
    @State private var launching: LaunchTarget?
    /// 新建 Agent 对话（带落点 = 从工作空间行进来）。
    @State private var newChat: NewChatRequest?

    var body: some View {
        HStack(spacing: 0) {
            if bench.sidebarVisible {
                IPadSidebar(hub: hub, bench: $bench, status: status, actions: sidebarActions)
                    .environment(\.deckOpener, opener)
                    .environment(\.ipadSidebarPanelWidth, panelWidth)
                    .transition(.move(edge: .leading))
                    .gesture(DragGesture(minimumDistance: 30).onEnded { value in
                        if value.translation.width < -80, abs(value.translation.height) < 60 { setSidebar(false) }
                    })
                SidebarResizeHandle(width: panelWidth, enabled: bench.sidebarPanelOpen, window: windowWidth,
                                    onCommit: { next in withAnimation(.snappy(duration: 0.2)) { sidebarWidth = Double(next) } },
                                    onCollapse: { withAnimation(.snappy(duration: 0.22)) { bench.collapseSidebarPanel() } })
            }
            VStack(spacing: 0) {
                LayoutTopBarHost(hub: hub, bench: $bench)
                WorkbenchTabBar(hub: hub, bench: $bench, onNewSession: { palette = .newSession },
                                onNewChat: { newChat = NewChatRequest() })
                WorkbenchGrid(hub: hub, bench: $bench, onNewSession: { palette = .newSession })
            }
            .overlay(alignment: .leading) { if !bench.sidebarVisible { edgeSwipe } }
        }
        .onGeometryChange(for: CGFloat.self) { $0.size.width } action: { windowWidth = $0 }
        .overlay {
            if let palette {
                CommandPalette(hub: hub, bench: bench, mode: palette, onAction: perform(palette:),
                               onDismiss: { self.palette = nil })
                    .transition(.opacity)
            }
        }
        .animation(.snappy(duration: 0.2), value: palette)
        .focusedSceneValue(\.workbenchCommands, WorkbenchCommandSink(perform: { perform($0) },
                                                                     canPerform: { bench.canPerform($0) }))
        .sheet(item: $panel) { panel in
            IPadPanelSheet(panel: panel, hub: hub, opener: opener, onNewChat: {
                self.panel = nil
                newChat = NewChatRequest()
            })
        }
        .sheet(item: $launching) { target in launchSheet(target) }
        .sheet(item: $newChat) { request in
            NewChatSheet(hub: hub, preset: request.preset) { route in
                newChat = nil
                open(DeckItem(chat: route))
            }
        }
        .onAppear(perform: restore)
        .onChange(of: bench) { _, next in if restored { stored = next.encoded } }
        .onChange(of: router.pending, initial: true) { _, _ in consumeRoute() }
        .onChange(of: panel) { _, _ in syncVisibleTab() }
        // 「管理电脑」（状态点按 / 添加电脑 / 调试 `-initialTab computers`）在 iPad 是侧栏「设备」视图，不弹 sheet
        .onChange(of: router.sheet) { _, _ in consumeComputersSheet() }
        #if DEBUG
        .task { await applyDebugLaunch() }
        #endif
    }

    // MARK: - 侧栏

    /// 侧栏收起时：左边缘向右滑呼出。
    private var edgeSwipe: some View {
        Color.clear
            .frame(width: 18)
            .contentShape(Rectangle())
            .gesture(DragGesture(minimumDistance: 20).onEnded { value in
                if value.translation.width > 60 { setSidebar(true) }
            })
            .accessibilityHidden(true)
    }

    /// 侧栏面板切到某视图（联系人 / 设备与工作空间同级，都在侧栏里，不弹 sheet）。
    private func showSidebar(_ view: SidebarView) {
        withAnimation(.snappy(duration: 0.25)) { bench.showSidebarView(view) }
    }

    /// 「管理电脑」请求落到侧栏设备视图（启动时由 restore 在窗口恢复之后调用，避免被恢复的状态覆盖）。
    private func consumeComputersSheet() {
        guard restored, router.sheet == .computers else { return }
        router.sheet = nil
        showSidebar(.devices)
    }

    /// 面板入口：联系人进侧栏；其余（Agent 对话 / 本机会话）仍是 sheet。
    private func present(_ next: IPadPanel) {
        if next == .contacts {
            panel = nil
            showSidebar(.contacts)
        } else {
            panel = next
        }
    }

    /// 面板实际宽度：存的值按当前窗口宽再夹一次（转竖屏 / 台前调度缩窗时自动让位）。
    private var panelWidth: CGFloat {
        SidebarWidth.clamp(CGFloat(sidebarWidth), window: windowWidth > 0 ? windowWidth : nil)
    }

    private func setSidebar(_ visible: Bool) {
        withAnimation(.snappy(duration: 0.25)) { bench.sidebarVisible = visible }
    }

    private var sidebarActions: IPadSidebarActions {
        IPadSidebarActions(palette: { palette = .all },
                           newSession: { palette = .newSession },
                           newChat: { newChat = NewChatRequest(preset: $0) },
                           launch: { launching = $0 },
                           panel: { present($0) })
    }

    // MARK: - 打开

    /// 面板（复用 iPhone 各 tab 视图）里点开的会话：进工作台标签，面板收起。
    private var opener: DeckOpener {
        DeckOpener(open: { open($0) },
                   openInNewPane: { open($0, placement: .beside) },
                   mirror: { group in
                       panel = nil
                       bench.mirror(PaletteRow.mirrorItems(group, computerId: group.computerId))
                   })
    }

    private func open(_ item: DeckItem, placement: WorkbenchState.Placement = .focused) {
        panel = nil
        palette = nil
        withAnimation(.snappy(duration: 0.2)) { bench.open(item, placement: placement) }
    }

    private func perform(_ command: WorkbenchCommand) {
        var request: WorkbenchRequest?
        withAnimation(.snappy(duration: 0.25)) { request = bench.perform(command) }
        switch request {
        case .newSession: palette = .newSession
        case .palette: palette = palette == nil ? .all : nil
        case nil: break
        }
    }

    private func perform(palette action: PaletteAction) {
        palette = nil
        switch action {
        case .command(let command): perform(command)
        case .showTab(let id): bench.show(id)
        case .destination(let destination): router.open(destination)
        case .launch(let target): launching = target
        case .mirror(let items): withAnimation(.snappy) { bench.mirror(items) }
        case .panel(let next): present(next)
        case .newChat: newChat = NewChatRequest()
        case .settings: router.sheet = .settings
        }
    }

    /// 跨入口跳转（命令面板 / 待处理 / 面板内搜索）：会话进标签；项目弹新建；
    /// 对话历史续接与 Bot 详情交给对应面板（目标留在 router 里由面板取走）。
    private func consumeRoute() {
        guard let destination = router.pending else { return }
        switch destination {
        case .chat(let route):
            _ = router.take(for: .chat)
            open(DeckItem(chat: route))
        case .terminal(let route):
            _ = router.take(for: .terminal)
            open(DeckItem(terminal: route))
        case .contact(let id, detail: false):
            _ = router.take(for: .contacts)
            open(.bot(id, title: hub.contacts.contact(id)?.name ?? "Bot"))
        case .contact:
            present(.contacts)
        case .project(let computerId, let workspaceId, let projectId):
            _ = router.take(for: .workspace)
            if let ws = hub.link(computerId)?.workspaces?.workspaces.first(where: { $0.id == workspaceId }),
               let project = ws.projects.first(where: { $0.id == projectId }) {
                panel = nil
                launching = LaunchTarget(computerId: computerId, workspace: ws, project: project)
            }
        case .chatList, .resume:
            panel = .chats
        }
        syncVisibleTab()
    }

    /// 轮询哪些数据：工作台常驻 = 工作区 + 镜像；面板打开时按面板。
    private func syncVisibleTab() {
        let tab = panel?.homeTab ?? .workspace
        if router.tab != tab { router.tab = tab }
    }

    // MARK: - 新建会话

    @ViewBuilder private func launchSheet(_ target: LaunchTarget) -> some View {
        if let link = hub.link(target.computerId), let workspaces = link.workspaces, let mirror = link.mirror {
            let cards = mirror.liveCards
            LaunchSheet(target: target, records: { workspaces.resumable(for: $0) },
                        running: { t in
                            guard let key = t.request.map({ normalizeProjectPath($0.cwd) }) else { return [] }
                            return cards.filter { normalizeProjectPath($0.projectPath ?? "") == key }
                        },
                        previews: mirror.previews, canWrite: link.canWrite,
                        onOpen: { card in
                            launching = nil
                            open(card.deckItem(computerId: link.id))
                        }, loadProfiles: { (try? await link.api?.launchProfiles()) ?? [] }) { chosen, tool, resumeId in
                // 直接按窗格网格创建，并默认「适配本机尺寸」（TerminalLaunchFit）
                let request = try await chosen.requireRequest(tool, resumeId: resumeId, api: link.api)
                let grid = launchGrid()
                let id = try await mirror.launch(request, tool: tool, resumeId: resumeId, grid: grid)
                // 打开的是已在跑的终端（续接去重）时不改它的尺寸：电脑上可能正开着
                if !mirror.lastLaunchReusedExisting { TerminalLaunchFit.register(sessionId: id, grid: grid) }
                launching = nil
                open(DeckItem(terminal: TerminalRoute(sessionId: id, title: request.title, computerId: link.id)))
            }
        } else {
            ProgressView("正在连接电脑…").padding()
        }
    }

    private func launchGrid() -> TerminalGeometry {
        let window = UIApplication.shared.connectedScenes.compactMap { ($0 as? UIWindowScene)?.keyWindow }.first
        let size = window?.bounds.size ?? .zero
        let scale = window?.screen.scale ?? 2
        return TerminalLaunchFit.launchGrid(window: size, cell: TerminalCellMetrics.cell(fontSize: 15, scale: scale))
    }

    // MARK: - 恢复

    /// 首次出现：调试启动参数 / 路由 > 窗口恢复 > 默认。
    private func restore() {
        guard !restored else { return }
        defer {
            restored = true
            consumeComputersSheet()
        }
        let defaults = UserDefaults.standard
        let launchRouted = defaults.string(forKey: "openSession") != nil || defaults.string(forKey: "openChat") != nil
            || defaults.string(forKey: "ipadTabs") != nil || defaults.string(forKey: "ipadMirror") != nil
        if !launchRouted, let saved = WorkbenchState.decode(stored) { bench = saved }
        if let id = defaults.string(forKey: "openSession") {
            bench.open(DeckItem(kind: .terminal, targetId: id, title: id))
        }
        syncVisibleTab()
        // 旧 `-initialTab` 落到对应面板（截图 / 联调沿用）
        switch defaults.string(forKey: "initialTab") {
        case "chat": if defaults.string(forKey: "openChat") == nil { panel = .chats }
        case "contacts": bench.showSidebarView(.contacts)
        case "search": palette = .all
        default: break
        }
    }

    #if DEBUG
    /// 调试 / 截图：`-ipadTabs t:<sessionId>,c:<chatId>,b:<电脑id/botId>,l:latest` 依次打开为标签；
    /// `-ipadSplit 1|2|4` 分屏数；`-ipadMirror <layoutId>` 等镜像数据到了后按该桌面布局分屏；
    /// `-ipadFocus <n>` 聚焦第 n 格（1-based）；`-ipadSidebar hidden`；`-ipadPalette all|new`（`-ipadPaletteQuery` 预填）。
    private func applyDebugLaunch() async {
        let defaults = UserDefaults.standard
        if let raw = defaults.string(forKey: "orientation"),
           let scene = UIApplication.shared.connectedScenes.compactMap({ $0 as? UIWindowScene }).first {
            let mask: UIInterfaceOrientationMask = raw == "landscape" ? .landscapeRight : .portrait
            scene.requestGeometryUpdate(.iOS(interfaceOrientations: mask))
        }
        if let raw = defaults.string(forKey: "ipadTabs") {
            var next = WorkbenchState()
            next.computerId = bench.computerId
            for token in raw.split(separator: ",") {
                let parts = token.split(separator: ":", maxSplits: 1).map(String.init)
                guard parts.count == 2, let item = debugItem(kind: parts[0], id: parts[1]) else { continue }
                next.open(item)
            }
            bench = next
        }
        if let split = SplitLayout(rawValue: defaults.integer(forKey: "ipadSplit")) { bench.setSplit(split) }
        if defaults.string(forKey: "ipadSidebar") == "hidden" { bench.sidebarVisible = false }
        if let mode = defaults.string(forKey: "ipadPalette") { palette = mode == "new" ? .newSession : .all }
        if let layoutId = defaults.string(forKey: "ipadMirror") {
            for _ in 0..<60 {
                if let (link, group) = hub.links.lazy.compactMap({ link in
                    link.mirror?.state.groups.first { $0.layoutId == layoutId }.map { (link, $0) }
                }).first {
                    bench.mirror(PaletteRow.mirrorItems(group, computerId: link.id))
                    break
                }
                try? await Task.sleep(for: .milliseconds(500))
            }
        }
        let focus = defaults.integer(forKey: "ipadFocus")
        if focus > 0 { bench.focus(cell: focus - 1) }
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

/// 一次「新建 Agent 对话」请求：preset 非 nil = 入口已定好落点（工作空间行），不再让用户从头选。
struct NewChatRequest: Identifiable {
    let id = UUID()
    var preset: LaunchTarget?
}
