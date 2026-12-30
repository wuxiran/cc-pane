import SwiftUI

/// 「终端」tab：全部在线电脑的布局镜像。标题即范围切换器（点按弹出布局 / 电脑选择器），
/// 内容区左右翻页在当前范围的布局间切换（首页「全部」）；按 pane 顺序排卡，点卡接管终端。
struct MirrorTabView: View {
    let hub: ConnectionHub
    @Environment(HomeRouter.self) private var router
    /// iPad 三栏：打开会话交给右侧窗格组（nil = iPhone 原有导航）。
    @Environment(\.deckOpener) private var opener
    @State private var path: [MirrorRoute]
    @State private var pendingKill: (card: MirrorCard, computerId: String)?
    @State private var killError: String?
    @State private var scheduling: TabScheduleTarget?
    @State private var scope = MirrorScope()
    @State private var showPicker: Bool
    /// `-mockMirror` 下追加的虚拟电脑（测多电脑密度）；启动时生成一次。
    @State private var mockExtras: [MirrorComputer]
    /// 顶部「N 个做完未看」点开 = 只看未读。
    @State private var unreadOnly = false
    /// 「已归档 / 稍后提醒」列表 sheet。
    @State private var showHidden = false
    /// 「稍后提醒 › 自定义…」的目标卡。
    @State private var customSnooze: SessionMarkBook.Marked?
    /// 打开「已归档」时所在的页（nil = 全部）。
    @State private var hiddenScope: String?

    private var marks: SessionMarks { hub.marks }

    /// 编排视图：各电脑最近的 TaskBinding（30s 一拉）与展开中的 master。
    @State private var orchestration = OrchestrationStore()
    @State private var expandedMasters: Set<String> = []

    private static let allPage = "__all__"

    init(hub: ConnectionHub) {
        self.hub = hub
        let defaults = UserDefaults.standard
        // 调试：`-openSession <id>` 启动后直接进入该会话终端（电脑按会话所在补上）
        // （`-openSessionTitle <标题>` 给导航栏标题，截图用）
        let debug = defaults.string(forKey: "openSession")
        let debugTitle = defaults.string(forKey: "openSessionTitle") ?? "调试会话"
        _path = State(initialValue: debug.map { [.terminal(TerminalRoute(sessionId: $0, title: debugTitle))] } ?? [])
        // 调试：`-layoutPicker YES` 启动即打开选择器
        _showPicker = State(initialValue: defaults.bool(forKey: "layoutPicker"))
        var extras: [MirrorComputer] = []
        #if DEBUG
        if defaults.bool(forKey: "mockMirror") {
            extras = MirrorFixture.extraComputers().map { entry in
                MirrorComputer(id: entry.id, name: entry.name, groups: entry.state.groups, isOnline: entry.online,
                               route: entry.online ? "局域网" : nil, savedAt: entry.state.savedAt)
            }
        }
        #endif
        _mockExtras = State(initialValue: extras)
    }

    var body: some View {
        NavigationStack(path: $path) {
            pages
                .background(DK.canvas)
                .overlay { emptyState }
                .navigationTitle("终端")
                .navigationBarTitleDisplayMode(.inline)
                .toolbar { toolbar }
                .homeTabChrome()
                .navigationDestination(for: MirrorRoute.self) { route in
                    destination(route)
                }
                // 只在终端 tab 根页可见时轮询（切走 / 进终端页即取消）
                .task { await orchestration.poll { hub.links } }
                .sheet(isPresented: $showPicker) {
                    LayoutPickerSheet(computers: computers, resolved: resolved, current: scope,
                                      status: { hub.link($0)?.status }) { next in
                        withAnimation(.snappy) { scope = next }
                    }
                }
                .confirmationDialog("关闭会话？", isPresented: killBinding, titleVisibility: .visible,
                                    presenting: pendingKill) { target in
                    Button("关闭会话", role: .destructive) { Task { await kill(target.card, on: target.computerId) } }
                } message: { target in
                    let base = "将终止「\(target.card.displayTitle)」及其整棵进程树。"
                    Text(hub.link(target.computerId)?
                        .endWarning(base, for: target.card.scheduleTarget(computerId: target.computerId)) ?? base)
                }
                .tabSchedulesSheet($scheduling, hub: hub)
                .sheet(isPresented: $showHidden) {
                    HiddenSessionsSheet(marks: marks, groups: hiddenScopeGroups, computerName: hubComputerName)
                }
                .sheet(item: $customSnooze) { target in
                    CustomSnoozeSheet(title: target.card.displayTitle) { date in
                        marks.snooze(target.computerId, target.card.sessionId, until: date)
                    }
                }
                .alert("关闭失败", isPresented: errorBinding) {
                    Button("好") {}
                } message: {
                    Text(killError ?? "")
                }
        }
        .onChange(of: router.pending, initial: true) { _, _ in
            guard case .terminal(let route)? = router.take(for: .terminal) else { return }
            if let opener { opener.open(DeckItem(terminal: route)) } else { path = [.terminal(route)] }
        }
        .deckForwarding($path) { $0.deckItem }
    }

    private func push(_ route: MirrorRoute) {
        if let opener { opener.open(route.deckItem) } else { path.append(route) }
    }

    /// 本栏（iPhone）的终端页 / 对话页。对话卡接同一个 chatId，与「对话」tab 同一个 ChatScreen。
    @ViewBuilder private func destination(_ route: MirrorRoute) -> some View {
        switch route {
        case .terminal(let route):
            TerminalDestination(link: link(for: route), sessionId: route.sessionId, title: route.title,
                                meta: route.meta)
        case .chat(let route):
            if let link = hub.link(route.computerId), let chats = link.chats {
                ChatScreen(route: route, service: chats.service, canWrite: link.canWrite,
                           desktopTabExists: link.hasDesktopChatTab(route.chatId))
            } else {
                ProgressView()
            }
        }
    }

    // MARK: - 数据

    /// 全部电脑（含 mock 虚拟电脑）；多电脑时组带上电脑名，id 已带电脑前缀不冲突。
    private var computers: [MirrorComputer] {
        let multi = hub.links.count + mockExtras.count > 1
        let real = hub.links.map { link in
            let name = hub.name(link.id)
            // 还没拉到 / 离线：用离线同步记下的上次卡片（打开有离线副本的会话可只读查看）
            let offline = offlineMirror(link)
            let groups = (offline?.mirrorGroups ?? link.mirror?.state.groups ?? []).map { group in
                var tagged = group
                tagged.computerId = link.id
                tagged.computerName = multi ? name : nil
                return tagged
            }
            return MirrorComputer(id: link.id, name: name, groups: groups, isOnline: link.status.isOnline,
                                  route: HomeStatus.routeLabel(link.via),
                                  savedAt: offline?.savedAt ?? link.mirror?.state.savedAt)
        }
        return real + mockExtras.map { extra in
            var tagged = extra
            tagged.groups = extra.groups.map { group in
                var g = group
                g.computerId = extra.id
                g.computerName = extra.name
                return g
            }
            return tagged
        }
    }

    private var resolved: ResolvedMirrorScope {
        resolveMirrorScope(scope, computers: computers,
                           preferredLayoutName: UserDefaults.standard.string(forKey: "mirrorLayout"))
    }

    /// 范围内的电脑连接（出错提示 / 空态判断用）。
    private var scopedLinks: [ComputerLink] {
        let id = resolved.computerId
        return hub.links.filter { id == nil || $0.id == id }
    }

    /// 离线同步记下的卡片：镜像还没拉到（刚启动 / 电脑离线），或电脑不在线且没有卡片时才用。
    private func offlineMirror(_ link: ComputerLink) -> OfflineMirrorSnapshot? {
        let live = link.mirror
        guard live?.loaded != true || (!link.status.isOnline && live?.state.isEmpty != false) else { return nil }
        return OfflineSync.shared.mirror(for: link.id)
    }

    private func link(for route: TerminalRoute) -> ComputerLink? {
        if !route.computerId.isEmpty { return hub.link(route.computerId) }
        return hub.links.first { $0.mirror?.state.groups.contains { $0.cards.contains { $0.sessionId == route.sessionId } } == true }
            ?? hub.links.first(where: \.status.isOnline)
    }

    // MARK: - 翻页

    /// 多页时用分页容器（左右滑切布局，纵向滚动与行左滑归各页 List 处理）；单页直接放 List。
    @ViewBuilder private var pages: some View {
        let resolved = self.resolved
        let ids = resolved.pageIds
        if ids.count > 1 {
            TabView(selection: pageSelection) {
                ForEach(ids, id: \.self) { id in
                    page(id, in: resolved).tag(id ?? Self.allPage)
                }
            }
            .tabViewStyle(.page(indexDisplayMode: .never))
        } else {
            page(ids.first ?? nil, in: resolved)
        }
    }

    /// 某一页包含的组：布局页 = 该布局，「全部」页 = 范围内全部。
    private func pageGroups(_ id: String?, in resolved: ResolvedMirrorScope) -> [MirrorGroup] {
        guard let id else { return resolved.groups }
        return resolved.groups.filter { $0.id == id }
    }

    /// 「已归档」sheet 的范围：打开时所在的页（数据随轮询更新）。
    private var hiddenScopeGroups: [MirrorGroup] { pageGroups(hiddenScope, in: resolved) }

    private func hubComputerName(_ id: String) -> String? {
        computers.count > 1 ? computers.first { $0.id == id }?.name : nil
    }

    private var pageSelection: Binding<String> {
        Binding(get: { resolved.layout?.id ?? Self.allPage },
                set: { id in scope = scope.paging(to: id == Self.allPage ? nil : id) })
    }

    private func page(_ id: String?, in resolved: ResolvedMirrorScope) -> some View {
        ScrollViewReader { proxy in
            List {
                ForEach(scopedLinks) { link in
                    if let issue = link.issue {
                        LinkIssueRow(name: hub.name(link.id), message: issue.message, symbol: issue.symbol).cardRow()
                    } else if let error = link.mirror?.error {
                        LinkIssueRow(name: hub.name(link.id), message: error, symbol: "exclamationmark.triangle").cardRow()
                    }
                    if MacPrivacyHint.needsHint(link.info) {
                        MacPrivacyHintRow(computerId: link.id, name: hub.name(link.id), info: link.info).cardRow()
                    }
                }
                let now = Date.now
                let scoped = pageGroups(id, in: resolved)
                let book = marks.book
                let unread = book.unread(in: scoped, now: now)
                if !unread.isEmpty || unreadOnly {
                    UnreadBar(count: unread.count, active: unreadOnly) {
                        withAnimation(.snappy) { unreadOnly.toggle() }
                    } markAllRead: {
                        withAnimation(.snappy) {
                            marks.markAllRead(unread)
                            unreadOnly = false
                        }
                    }
                    .cardRow(top: 6, bottom: 2)
                }
                // 编排：「全部」页（只有一页时即该页）列出全部分组，没有时给一行空态；
                // 布局页只列与该页有关的分组（master 或 worker 在本页）。只看未读时不显示。
                if !unreadOnly {
                    let allPage = id == nil || resolved.pageIds.count <= 1
                    orchestrationSection(touching: allPage ? nil : Set(scoped.flatMap(\.cards).map(\.sessionId)))
                }
                if unreadOnly {
                    ForEach(unread) { item in row(item.card, computerId: item.computerId).id(item.id) }
                    if unread.isEmpty {
                        Text("都看过了").font(.footnote).foregroundStyle(.secondary)
                            .frame(maxWidth: .infinity).cardRow(top: 20, bottom: 20)
                    }
                } else if let id, let group = resolved.groups.first(where: { $0.id == id }) {
                    if LayoutStrip.isUseful(group) {
                        LayoutStrip(group: group) { ordinal in
                            if let card = group.cards.first(where: { $0.paneOrdinal == ordinal }) {
                                withAnimation(.snappy) { proxy.scrollTo(card.id, anchor: .top) }
                            }
                        }
                        .cardRow(top: 6, bottom: 2)
                    }
                    ForEach(book.arrange(group, now: now).cards) { card in
                        row(card, computerId: group.computerId).id(card.id)
                    }
                } else if id == nil {
                    ForEach(resolved.groups) { group in
                        let shown = book.arrange(group, now: now)
                        if !shown.cards.isEmpty {
                            sectionHeader(group).cardRow(top: 14, bottom: 2)
                            ForEach(shown.cards) { card in row(card, computerId: group.computerId) }
                        }
                    }
                }
                if !unreadOnly {
                    let hidden = book.hidden(in: scoped, now: now)
                    if !hidden.archived.isEmpty || !hidden.snoozed.isEmpty {
                        HiddenEntryRow(archived: hidden.archived.count, snoozed: hidden.snoozed.count) {
                            hiddenScope = id
                            showHidden = true
                        }
                        .cardRow(top: 14, bottom: 14)
                    }
                }
            }
            .listStyle(.plain)
            .scrollContentBackground(.hidden)
            .background(DK.canvas)
            .readableContentWidth()
            .refreshable {
                await hub.refreshAll()
                await orchestration.refresh(scopedLinks, force: true)
            }
            #if DEBUG
            // 调试：`-autoScroll YES` 3 秒后滚到列表底部（截图验证 tab 栏下滑收起）
            .task {
                guard UserDefaults.standard.bool(forKey: "autoScroll"), id == resolved.layout?.id else { return }
                try? await Task.sleep(for: .seconds(3))
                let last = resolved.groups.first { $0.id == id }?.cards.last
                if let last { withAnimation { proxy.scrollTo(last.id, anchor: .bottom) } }
            }
            #endif
        }
    }

    /// 「全部」页的布局分节头：缩略图 + 名称 + 电脑 + 相位汇总；点按进入该布局页。
    private func sectionHeader(_ group: MirrorGroup) -> some View {
        Button {
            withAnimation(.snappy) { scope = scope.paging(to: group.id) }
        } label: {
            HStack(spacing: 10) {
                LayoutPreview(group: group)
                    .frame(width: 34, height: 22)
                VStack(alignment: .leading, spacing: 1) {
                    HStack(spacing: 4) {
                        if group.isCurrentLayout {
                            Image(systemName: "desktopcomputer")
                                .font(.caption2.weight(.bold))
                                .foregroundStyle(Color.accentColor)
                                .accessibilityLabel("桌面当前布局")
                        }
                        Text(group.title).font(.subheadline.weight(.semibold)).lineLimit(1)
                    }
                    if let computer = group.computerName {
                        Text(computer).font(.caption2).foregroundStyle(.secondary).lineLimit(1)
                    }
                }
                Spacer(minLength: 4)
                PhaseCountsRow(counts: group.counts)
                Image(systemName: "chevron.right")
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(.tertiary)
            }
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityHint("查看该布局")
    }

    private func row(_ card: MirrorCard, computerId: String) -> some View {
        let link = hub.link(computerId)
        let canWrite = link?.canWrite ?? false
        let route = MirrorRoute(card, computerId: computerId)
        // 对话卡没有终端输出可预览，也不能当 PTY 杀（关桌面标签不归手机管）
        let killable = canWrite && !card.isAgentChat
        let unread = marks.isUnread(computerId, card.sessionId)
        let pinned = marks.isPinned(computerId, card.sessionId)
        let master = orchestrationIndexes[computerId]?.masterOfWorker[card.sessionId]
        let openMaster = master.map { master in { push(MirrorRoute(master, computerId: computerId)) } }
        let schedule = card.scheduleTarget(computerId: computerId)
        let schedules = link?.activeSchedules(schedule) ?? 0
        return Button {
            push(route)
        } label: {
            MirrorCardRow(card: card, preview: link?.mirror?.previews[card.sessionId], unread: unread, pinned: pinned,
                          masterTitle: master?.displayTitle, onMaster: openMaster,
                          syncedAt: card.isAgentChat ? nil : OfflineSync.shared.syncedAt(card.sessionId),
                          offline: link?.status.isOnline != true,
                          queued: SendQueueStore.shared.count(card.sessionId), schedules: schedules)
        }
        .buttonStyle(PressableCardStyle())
        .hoverEffect(.lift)
        .cardRow()
        .task(id: "\(card.sessionId)#\((link?.mirror?.tick ?? 0) / 3)") {
            if !card.isAgentChat { await link?.mirror?.loadPreview(for: card.sessionId) }
        }
        .swipeActions(edge: .leading) {
            if !card.isAgentChat {
                Button(unread ? "已读" : "未读", systemImage: unread ? "envelope.open" : "envelope.badge") {
                    marks.setUnread(computerId, card.sessionId, !unread)
                }
                .tint(.blue)
            }
            Button(pinned ? "取消置顶" : "置顶", systemImage: pinned ? "pin.slash" : "pin") {
                withAnimation(.snappy) { marks.setPinned(computerId, card.sessionId, !pinned) }
            }
            .tint(.orange)
        }
        .swipeActions(edge: .trailing) {
            if killable {
                Button("关闭", systemImage: "xmark", role: .destructive) { askKill(card, computerId) }
            }
            Button("归档", systemImage: "archivebox") {
                withAnimation(.snappy) { marks.setArchived(computerId, card.sessionId, true) }
            }
            .tint(.gray)
            Button("稍后", systemImage: "clock") {
                withAnimation(.snappy) {
                    marks.snooze(computerId, card.sessionId, until: SnoozeOption.oneHour.date(from: .now))
                }
            }
            .tint(.indigo)
        }
        .contextMenu {
            if let master, let openMaster {
                Button("打开 master：\(master.displayTitle)", systemImage: "arrow.up.circle", action: openMaster)
            }
            Section {
                Button(pinned ? "取消置顶" : "置顶", systemImage: pinned ? "pin.slash" : "pin") {
                    marks.setPinned(computerId, card.sessionId, !pinned)
                }
                if !card.isAgentChat {
                    Button(unread ? "标记已读" : "标记未读", systemImage: unread ? "envelope.open" : "envelope.badge") {
                        marks.setUnread(computerId, card.sessionId, !unread)
                    }
                }
                Menu("稍后提醒", systemImage: "clock") {
                    ForEach(SnoozeOption.allCases) { option in
                        Button(option.label) {
                            marks.snooze(computerId, card.sessionId, until: option.date(from: .now))
                        }
                    }
                    Button("自定义…") {
                        customSnooze = SessionMarkBook.Marked(computerId: computerId, card: card,
                                                              mark: SessionMark(lastSeen: .now))
                    }
                }
                TabScheduleMenuItem(count: schedules, action: link?.schedulesSupported == true ? { scheduling = schedule } : nil)
                Button("归档", systemImage: "archivebox") { marks.setArchived(computerId, card.sessionId, true) }
            }
            if !card.isAgentChat {
                let meta = card.shareMeta
                if let tab = meta.tabId {
                    Button("复制 CCP ID", systemImage: "number") { UIPasteboard.general.string = tab }
                }
                Button("复制会话 ID", systemImage: "number.square") { UIPasteboard.general.string = card.sessionId }
                if let command = SessionShare.resumeCommand(meta) {
                    Button("复制恢复命令", systemImage: "terminal") { UIPasteboard.general.string = command }
                }
                OfflineSyncMenu(sessionId: card.sessionId)
            }
            if let opener {
                Button("在旁边的分屏打开", systemImage: "rectangle.split.2x1") { opener.openInNewPane(route.deckItem) }
            }
            if killable {
                Button("关闭会话", systemImage: "xmark.circle", role: .destructive) { askKill(card, computerId) }
            }
        }
    }

    // MARK: - 编排

    /// 范围内各电脑的 worker → master 解析（卡片来自该电脑全部镜像组）。
    private var orchestrationIndexes: [String: OrchestrationIndex] {
        var result: [String: OrchestrationIndex] = [:]
        for link in hub.links {
            let cards = (link.mirror?.state.groups ?? []).flatMap(\.cards)
            result[link.id] = orchestration.index(for: link.id, cards: cards)
        }
        return result
    }

    /// - sessionIds：nil = 全部分组（无分组时显示一行空态，让入口可被发现）；否则只列与这些卡有关的分组。
    @ViewBuilder private func orchestrationSection(touching sessionIds: Set<String>?) -> some View {
        let indexes = orchestrationIndexes
        let groups = scopedLinks.flatMap { link -> [OrchestrationGroup] in
            guard let index = indexes[link.id] else { return [] }
            return sessionIds.map { index.groups(touching: $0) } ?? index.groups
        }
        let anyOnline = scopedLinks.contains { $0.status.isOnline }
        if !groups.isEmpty {
            let multi = scopedLinks.count > 1
            let masters = groups.filter { $0.kind == .live }.count
            SectionLabel(title: "编排", systemImage: "point.3.connected.trianglepath.dotted",
                         trailing: masters > 0 ? "\(masters) 个 master" : "\(groups.count) 组")
                .cardRow(top: 10, bottom: 0)
            ForEach(groups, id: \.listId) { group in
                OrchestrationGroupCard(
                    group: group,
                    expanded: expandedMasters.contains(group.listId),
                    onToggle: {
                        withAnimation(.snappy) {
                            if expandedMasters.remove(group.listId) == nil { expandedMasters.insert(group.listId) }
                        }
                    },
                    onOpen: { card in push(MirrorRoute(card, computerId: group.computerId)) },
                    computerName: multi ? hub.name(group.computerId) : nil
                )
                .cardRow()
            }
        } else if sessionIds == nil, anyOnline, !resolved.groups.isEmpty {
            SectionLabel(title: "编排", systemImage: "point.3.connected.trianglepath.dotted")
                .cardRow(top: 10, bottom: 0)
            Text("最近没有派发的任务")
                .font(.footnote)
                .foregroundStyle(.secondary)
                .frame(maxWidth: .infinity, alignment: .leading)
                .cardRow(top: 2, bottom: 4)
        }
    }

    @ViewBuilder private var emptyState: some View {
        let links = scopedLinks
        let loaded = links.contains { $0.mirror?.loaded == true } || links.allSatisfy { !$0.status.isOnline && $0.status != .connecting }
        if !loaded && resolved.groups.isEmpty {
            ProgressView()
        } else if resolved.groups.isEmpty {
            let snapshot = links.contains { $0.mirror?.state.snapshotAvailable == true }
            ContentUnavailableView {
                Label(snapshot ? "电脑当前没有在跑的会话" : "电脑未运行或未打开 CC-Panes 前端",
                      systemImage: "desktopcomputer.trianglebadge.exclamationmark")
            } description: {
                Text("到「工作区」点按项目即可启动一个")
            }
        }
    }

    // MARK: - 标题

    @ToolbarContentBuilder private var toolbar: some ToolbarContent {
        ToolbarItem(placement: .principal) { headerButton }
        ToolbarItemGroup(placement: .topBarTrailing) {
            if let opener, let layout = resolved.layout {
                Button("按此布局分屏", systemImage: "rectangle.split.2x2") { opener.mirror(layout) }
                    .help("在右侧按桌面「\(layout.title)」的分屏同时打开（最多 4 格）")
            }
            if let id = resolved.layout?.computerId ?? resolved.computerId,
               hub.link(id)?.mirror?.state.stale == true {
                StatusPill(systemImage: "clock.badge.exclamationmark", text: "数据陈旧", color: .orange)
            }
        }
    }

    /// 标题 = 当前范围（布局名 ▾ + 页码）；副标题 = 电脑 · 会话数 · 同步时间。点按打开选择器。
    private var headerButton: some View {
        let resolved = self.resolved
        let header = mirrorHeader(resolved, computers: computers)
        return Button { showPicker = true } label: {
            VStack(spacing: 0) {
                HStack(spacing: 5) {
                    Text(header.title)
                        .font(.headline)
                        .lineLimit(1)
                        .truncationMode(.middle)
                    if let page = resolved.pageLabel {
                        Text(page)
                            .font(.caption2.weight(.semibold))
                            .monospacedDigit()
                            .foregroundStyle(.secondary)
                            .padding(.horizontal, 5)
                            .padding(.vertical, 1)
                            .background(DK.inset, in: Capsule())
                            .contentTransition(.numericText())
                    }
                    Image(systemName: "chevron.down")
                        .font(.caption2.weight(.bold))
                        .foregroundStyle(.secondary)
                }
                TimelineView(.periodic(from: .now, by: 5)) { context in
                    Text(subtitle(header, now: context.date))
                        .font(.caption2)
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                }
            }
            .frame(maxWidth: 260)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel("切换布局，当前 \(header.title)\(resolved.pageLabel.map { "，第 \($0)" } ?? "")")
        .accessibilityHint(header.subtitle)
    }

    private func subtitle(_ header: MirrorHeader, now: Date) -> String {
        guard let saved = header.savedAt else { return header.subtitle }
        return header.subtitle + " · " + syncAgoText(saved, now: now)
    }

    // MARK: - 关闭会话

    private var killBinding: Binding<Bool> {
        Binding(get: { pendingKill != nil }, set: { if !$0 { pendingKill = nil } })
    }

    private var errorBinding: Binding<Bool> {
        Binding(get: { killError != nil }, set: { if !$0 { killError = nil } })
    }

    private func askKill(_ card: MirrorCard, _ computerId: String) {
        hub.link(computerId)?.tabSchedules?.refreshIfDue()
        pendingKill = (card, computerId)
    }

    private func kill(_ card: MirrorCard, on computerId: String) async {
        guard let mirror = hub.link(computerId)?.mirror else { return }
        do {
            try await mirror.kill(card.sessionId)
            await hub.link(computerId)?.tabSchedules?.reload()
        } catch APIError.forbidden {
            killError = "远程只读模式已拦截。可在桌面端开启「允许已登录的远程会话写入」。"
        } catch {
            killError = error.localizedDescription
        }
    }
}
