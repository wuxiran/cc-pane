import SwiftUI

/// iPhone 的侧边栏：从首页左上角打开。上面是去各处的入口，下面是工作空间（点一下首页就只看它）。
/// 左下角的齿轮打开「我的」（电脑、额度、传输文件、设置…），右下角是「新会话」。
struct HomeDrawer: View {
    let hub: ConnectionHub
    let status: HomeStatus
    @Environment(HomeRouter.self) private var router
    @AppStorage(WorkspaceScope.storageKey) private var scopeRaw = ""
    /// 工作空间只列有任务的（有会话开着的）。
    @AppStorage("ccpanes.drawer.onlyBusy") private var onlyBusy = false
    /// 手动展开 / 收起过的工作空间（没动过的按默认：选中的、有会话在等你或在跑的展开）。
    @State private var toggled: [String: Bool] = [:]

    /// 侧边栏里最多列几个工作空间；更多的去「全部工作空间」。
    static let workspaceLimit = 8

    private var scope: WorkspaceScope? {
        WorkspaceScope(raw: scopeRaw).flatMap { hub.workspace($0) == nil ? nil : $0 }
    }

    var body: some View {
        VStack(spacing: 0) {
            header
            ScrollView {
                VStack(alignment: .leading, spacing: 2) {
                    places
                    workspaces
                }
                .padding(.horizontal, 12)
                .padding(.bottom, 96)
            }
        }
        .overlay(alignment: .bottom) { footer }
        .background(DK.card.ignoresSafeArea())
    }

    // MARK: - 头

    private var header: some View {
        HStack {
            Text("CC-Panes").font(.title3.weight(.semibold))
            Spacer()
            Button { go { router.page = .search } } label: {
                Image(systemName: "magnifyingglass")
                    .font(.system(size: 17, weight: .medium))
                    .frame(width: 44, height: 44)
                    .background(DK.inset, in: Circle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel("搜索")
            .accessibilityIdentifier("drawer-search")
        }
        .padding(.leading, 26)
        .padding(.trailing, 14)
        .padding(.vertical, 10)
    }

    // MARK: - 去处

    @ViewBuilder private var places: some View {
        let inbox = hub.chatPending + hub.chatUnread + hub.terminalBadge
        DrawerRow(title: "全部会话", symbol: "bubble.left.and.text.bubble.right",
                  selected: router.tab == .sessions && scope == nil, trailing: inbox > 0 ? "\(inbox)" : nil) {
            go {
                scopeRaw = ""
                router.tab = .sessions
            }
        }
        .accessibilityIdentifier("drawer-all")
        DrawerRow(title: "定时任务", symbol: "calendar.badge.clock") { go { router.sheet = .automations } }
        DrawerRow(title: "通讯录", symbol: "person.2",
                  trailing: hub.contacts.remotePending > 0 ? "\(hub.contacts.remotePending)" : nil) {
            go { router.page = .contacts }
        }
    }

    // MARK: - 工作空间

    @ViewBuilder private var workspaces: some View {
        let groups = hub.workspaceChoiceGroups
        let all = Self.busyFirst(groups.flatMap(\.choices))
        if !all.isEmpty {
            let busy = all.filter { $0.top != nil }
            HStack(spacing: 14) {
                Text(onlyBusy ? "工作空间 · 有任务的" : "工作空间")
                Spacer()
                Button { onlyBusy.toggle() } label: {
                    Image(systemName: onlyBusy ? "line.3.horizontal.decrease.circle.fill" : "line.3.horizontal.decrease.circle")
                        .font(.system(size: 17))
                        .foregroundStyle(onlyBusy ? Color.accentColor : Color.secondary)
                        .frame(width: 32, height: 32)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel("只看有任务的工作空间")
                .accessibilityAddTraits(onlyBusy ? .isSelected : [])
                .accessibilityIdentifier("drawer-only-busy")
                Button("管理") { go { router.tab = .workspace } }
                    .accessibilityIdentifier("drawer-manage-workspaces")
            }
            .font(.footnote)
            .foregroundStyle(.secondary)
            .padding(.horizontal, 14)
            .padding(.top, 18)
            .padding(.bottom, 4)
            if onlyBusy, busy.isEmpty {
                Text("现在没有开着的会话").font(.subheadline).foregroundStyle(.secondary)
                    .padding(.horizontal, 14).frame(height: 44)
            }
            // 只看有任务的：全列出来，不截断
            ForEach(onlyBusy ? busy : Self.shown(all, selected: scope)) { choice in
                workspaceRow(choice)
                if isOpen(choice) {
                    ForEach(sessions(choice)) { session in sessionRow(session) }
                }
            }
            if !onlyBusy, all.count > Self.workspaceLimit {
                Button("全部 \(all.count) 个工作空间") { go { router.tab = .workspace } }
                    .font(.subheadline)
                    .foregroundStyle(.secondary)
                    .padding(.horizontal, 14)
                    .frame(height: 44)
            }
        }
    }

    /// 工作空间一行：左边小箭头展开 / 收起它开着的会话，点名字 = 首页只看它，右边是会话数（等你、在跑的才上色），
    /// 最右一个淡淡的加号在它里面新开终端或对话。
    private func workspaceRow(_ choice: WorkspaceChoice) -> some View {
        let selected = router.tab == .sessions && choice.scope == scope
        let open = isOpen(choice)
        let toggle = { withAnimation(.snappy(duration: 0.2)) { toggled[choice.id] = !open } }
        return HStack(spacing: 0) {
            Button(action: toggle) {
                Image(systemName: "chevron.right")
                    .font(.system(size: 11, weight: .semibold))
                    .foregroundStyle(.tertiary)
                    .rotationEffect(.degrees(open ? 90 : 0))
                    .frame(width: 26, height: 44)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .opacity(choice.top == nil ? 0 : 1)
            .disabled(choice.top == nil)
            .accessibilityLabel(open ? "收起 \(choice.workspace.displayName) 的会话" : "展开 \(choice.workspace.displayName) 的会话")
            Button {
                go {
                    scopeRaw = choice.scope.raw
                    router.tab = .sessions
                }
            } label: {
                HStack(spacing: 8) {
                    Text(choice.workspace.displayName).font(.body).lineLimit(1)
                    Spacer(minLength: 4)
                    if let top = choice.top {
                        Text(choice.summary).font(.footnote).monospacedDigit()
                            .foregroundStyle(top >= .running ? top.color : Color.secondary.opacity(0.7))
                    }
                }
                .frame(minHeight: 44)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityAddTraits(selected ? .isSelected : [])
            Menu {
                Button("开终端（Claude / Codex / Shell）", systemImage: "apple.terminal") {
                    router.open(.project(computerId: choice.computerId, workspaceId: choice.workspace.id, projectId: ""))
                }
                Button("新建 Agent 对话", systemImage: "bubble.left.and.text.bubble.right") {
                    go {
                        scopeRaw = choice.scope.raw
                        router.tab = .sessions
                        router.composing = true
                    }
                }
            } label: {
                Image(systemName: "plus")
                    .font(.system(size: 13, weight: .medium))
                    .foregroundStyle(Color.secondary.opacity(0.7))
                    .frame(width: 34, height: 44)
                    .contentShape(Rectangle())
            }
            .tint(.secondary)
            .accessibilityLabel("在 \(choice.workspace.displayName) 新开")
        }
        .padding(.leading, 2)
        .padding(.trailing, 4)
        .background(selected ? DK.inset : Color.clear, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
    }

    /// 工作空间下面的一条开着的会话（终端或 Agent 对话）：点一下直接进去。只有色点、标题和右边一个小词。
    private func sessionRow(_ session: HomeSession) -> some View {
        let noteworthy = session.state.needsYou || session.state == .running || session.state == .unread
        return Button { open(session) } label: {
            HStack(spacing: 10) {
                Circle().fill(session.state.color.opacity(noteworthy ? 1 : 0.55)).frame(width: 6, height: 6)
                Text(session.title).font(.subheadline).lineLimit(1)
                    .foregroundStyle(noteworthy ? Color.primary : Color.primary.opacity(0.75))
                if !session.isTerminal {
                    Image(systemName: "bubble.left").font(.caption2).foregroundStyle(.tertiary).accessibilityLabel("Agent 对话")
                }
                Spacer(minLength: 6)
                Text(noteworthy ? session.state.label : shortRelative(session.updatedAt) ?? "")
                    .font(.caption)
                    .foregroundStyle(noteworthy ? session.state.color : Color.secondary.opacity(0.6))
                    .fixedSize()
            }
            .padding(.leading, 30)
            .padding(.trailing, 16)
            .frame(minHeight: 36)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityHint("打开这个会话")
    }

    private func isOpen(_ choice: WorkspaceChoice) -> Bool {
        guard choice.top != nil else { return false }
        if let manual = toggled[choice.id] { return manual }
        return choice.scope == scope || (choice.top ?? .idle) >= .running
    }

    /// 这个工作空间里开着的会话：等你的在前，然后在跑的、做完未看的、空闲的；同档按最近活动。
    private func sessions(_ choice: WorkspaceChoice) -> [HomeSession] {
        guard let link = hub.link(choice.computerId) else { return [] }
        let source = hub.homeSource(link, cards: link.mirror?.liveCards ?? []).scoped(to: choice.workspace)
        func rank(_ state: HomeSessionState) -> Int {
            switch state {
            case .approval, .waiting: 0
            case .running: 1
            case .unread: 2
            case .failed: 3
            case .idle: 4
            case .offline: 5
            }
        }
        return SessionHome.sessions(source, book: hub.marks.book).sorted { a, b in
            let x = rank(a.state), y = rank(b.state)
            if x != y { return x < y }
            return (a.updatedAt ?? .distantPast) > (b.updatedAt ?? .distantPast)
        }
    }

    private func open(_ session: HomeSession) {
        switch session.kind {
        case .card(let card): router.open(card.destination(computerId: session.computerId))
        case .chat(let chat):
            router.open(.chat(ChatRoute(chatId: chat.chatId, title: chat.displayTitle, engineId: chat.engineId,
                                        computerId: session.computerId)))
        case .local: break
        }
    }

    /// 有任务的排最上面：等你的 > 在跑的 > 空闲的 > 没有会话的；同一档里保持原来的顺序（置顶、最近用的在前）。
    static func busyFirst(_ all: [WorkspaceChoice]) -> [WorkspaceChoice] {
        all.enumerated().sorted { a, b in
            let x = a.element.top?.rawValue ?? -1, y = b.element.top?.rawValue ?? -1
            return x != y ? x > y : a.offset < b.offset
        }.map(\.element)
    }

    /// 侧边栏里列哪些：前几个（置顶、最近用的在前），选中的那个不在其中时顶掉最后一个。
    static func shown(_ all: [WorkspaceChoice], selected: WorkspaceScope?, limit: Int = workspaceLimit) -> [WorkspaceChoice] {
        var head = Array(all.prefix(limit))
        if let selected, !head.contains(where: { $0.scope == selected }),
           let chosen = all.first(where: { $0.scope == selected }) {
            if head.count == limit { head.removeLast() }
            head.append(chosen)
        }
        return head
    }

    // MARK: - 底

    private var footer: some View {
        HStack(alignment: .bottom) {
            Button { go { router.sheet = .computers } } label: {
                Image(systemName: "gearshape")
                    .font(.system(size: 19, weight: .medium))
                    .frame(width: 52, height: 52)
                    .background(DK.inset, in: Circle())
                    .background(DK.card, in: Circle())
                    .overlay(alignment: .topTrailing) {
                        Circle().fill(status.level.color).frame(width: 10, height: 10)
                            .overlay(Circle().strokeBorder(DK.card, lineWidth: 2))
                            .offset(x: -2, y: 2)
                    }
                    .shadow(color: .black.opacity(0.3), radius: 8, y: 3)
            }
            .buttonStyle(.plain)
            .accessibilityLabel("我的：电脑、额度与设置")
            .accessibilityValue([status.title, status.detail ?? status.level.label].joined(separator: "，"))
            .accessibilityIdentifier("drawer-settings")
            Spacer()
            NewSessionFab {
                Button("新建 Agent 对话", systemImage: "bubble.left.and.text.bubble.right") {
                    go {
                        router.tab = .sessions
                        router.composing = true
                    }
                }
                if let scope, let workspace = hub.workspace(scope) {
                    Button("在「\(workspace.displayName)」开终端", systemImage: "apple.terminal") {
                        router.open(.project(computerId: scope.computerId, workspaceId: scope.workspaceId, projectId: ""))
                    }
                } else {
                    Menu("开终端", systemImage: "apple.terminal") {
                        WorkspaceMenuItems(groups: hub.workspaceChoiceGroups, selected: nil) { picked in
                            router.open(.project(computerId: picked.computerId, workspaceId: picked.workspaceId, projectId: ""))
                        }
                    }
                }
            }
            .accessibilityIdentifier("drawer-new")
        }
        .padding(.horizontal, 20)
        .padding(.bottom, 12)
        .padding(.top, 28)
        .background(LinearGradient(colors: [DK.card.opacity(0), DK.card], startPoint: .top, endPoint: .center)
            .allowsHitTesting(false))
    }

    private func go(_ action: () -> Void) {
        action()
        router.drawerOpen = false
    }
}

/// 侧边栏的一行：图标 + 名称 + 右侧小字；选中的有一块圆角底。
private struct DrawerRowLabel<Trailing: View>: View {
    let title: String
    let symbol: String?
    let selected: Bool
    @ViewBuilder var trailing: Trailing

    var body: some View {
        HStack(spacing: 14) {
            if let symbol {
                Image(systemName: symbol).font(.system(size: 17)).foregroundStyle(.secondary).frame(width: 24)
            }
            Text(title).font(.body).lineLimit(1)
            Spacer(minLength: 8)
            trailing.font(.footnote).foregroundStyle(.secondary)
        }
        .padding(.horizontal, 14)
        .frame(height: 46)
        .background(selected ? DK.inset : Color.clear, in: Capsule())
        .contentShape(Capsule())
        .accessibilityAddTraits(selected ? .isSelected : [])
    }
}

private struct DrawerRow: View {
    let title: String
    let symbol: String
    var selected = false
    var trailing: String?
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            DrawerRowLabel(title: title, symbol: symbol, selected: selected) {
                if let trailing { Text(trailing).monospacedDigit() }
            }
        }
        .buttonStyle(.plain)
    }
}

/// 把侧边栏盖在首页上：左侧滑入，右边压暗，点暗处或往左拖关掉。
struct HomeDrawerHost<Content: View, Drawer: View>: View {
    @Binding var open: Bool
    @ViewBuilder var content: Content
    @ViewBuilder var drawer: Drawer
    @GestureState private var drag: CGFloat = 0

    var body: some View {
        GeometryReader { geo in
            let width = min(330, geo.size.width * 0.86)
            ZStack(alignment: .leading) {
                content
                    .accessibilityHidden(open)
                if open {
                    Color.black.opacity(0.55)
                        .ignoresSafeArea()
                        .onTapGesture { open = false }
                        .transition(.opacity)
                        .accessibilityLabel("关闭菜单")
                        .accessibilityAddTraits(.isButton)
                        .accessibilityIdentifier("drawer-dim")
                    drawer
                        .frame(width: width)
                        .offset(x: min(0, drag))
                        .gesture(DragGesture(minimumDistance: 12)
                            .updating($drag) { value, state, _ in state = value.translation.width }
                            .onEnded { value in
                                if value.translation.width < -width * 0.3 || value.predictedEndTranslation.width < -width * 0.6 {
                                    open = false
                                }
                            })
                        .transition(.move(edge: .leading))
                }
            }
            .animation(.snappy(duration: 0.26), value: open)
        }
    }
}
