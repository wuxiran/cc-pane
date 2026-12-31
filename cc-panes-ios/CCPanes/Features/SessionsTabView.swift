import SwiftUI

/// iPhone 首页「会话」：终端、Agent 对话、本机对话和历史合成一份（规则见 `SessionHome`）。
/// 需要你 → 团队（leader 带着 worker）→ 做完未看 → 进行中 → 空闲 → 最近。
struct SessionsTabView: View {
    enum Route: Hashable {
        case terminal(TerminalRoute)
        case chat(ChatRoute)
        case history

        init(_ card: MirrorCard, computerId: String) {
            switch MirrorRoute(card, computerId: computerId) {
            case .terminal(let route): self = .terminal(route)
            case .chat(let route): self = .chat(route)
            }
        }
    }

    let hub: ConnectionHub
    private let local = LocalEnvironment.shared
    @Environment(HomeRouter.self) private var router
    @Environment(SessionMarks.self) private var marks
    @State private var path: [Route]
    @State private var orchestration = OrchestrationStore()
    @State private var expanded: Set<String> = []
    @State private var showFinished: Set<String> = []
    /// 只看某个桌面布局（`MirrorGroup.id`，已带电脑前缀）；nil = 全部。
    @State private var layoutId: String?
    /// 只看某个工作空间（`WorkspaceScope.raw`）；空 = 全部。记在手机上。
    @AppStorage(WorkspaceScope.storageKey) private var scopeRaw = ""
    @State private var showNew = false
    @State private var showHidden = false
    @State private var resuming: String?
    @State private var problem: String?
    @State private var pendingKill: HomeSession?
    @State private var switching: HomeSession?
    @State private var scheduling: TabScheduleTarget?
    /// 正在挑怎么启动的目标（工作空间或它的某个项目）：启动面板直接盖在这一页上。
    @State private var launching: LaunchTarget?

    init(hub: ConnectionHub) {
        self.hub = hub
        _path = State(initialValue: Self.debugPath())
        _showNew = State(initialValue: UserDefaults.standard.bool(forKey: "openNewChat"))
    }

    var body: some View {
        NavigationStack(path: $path) {
            let home = self.home
            list(home)
                .overlay { emptyState(home) }
                .refreshable {
                    await hub.refreshAll()
                    await orchestration.refresh(hub.links, force: true)
                }
                .navigationTitle(scopedWorkspace?.displayName ?? selectedLayout?.title ?? "全部会话")
                // 侧边栏开着时它自己有一个「新会话」，这里的藏掉，免得露出两个
                .overlay(alignment: .bottomTrailing) { if !router.drawerOpen { fab } }
                .homeTabChrome()
                .toolbar { toolbar }
                .navigationDestination(for: Route.self) { destination($0) }
                .task { await orchestration.poll { hub.links } }
                #if DEBUG
                .task { await openSchedulesForDebug() }
                #endif
                .sheet(isPresented: $showNew) {
                    NewChatSheet(hub: hub) { route in
                        showNew = false
                        path.append(.chat(route))
                    }
                }
                .task { await QuotaStore.shared.poll { hub.links } }
                .sheet(item: $switching) { session in
                    if let link = hub.link(session.computerId), let api = link.api {
                        SwitchProfileSheet(api: api, computerId: link.id, sessionId: session.sessionId) { _, _ in
                            Task { await link.mirror?.refresh() }
                        }
                    }
                }
                .sheet(isPresented: $showHidden) {
                    HiddenSessionsSheet(marks: marks, groups: groups, computerName: { multi ? hub.name($0) : nil })
                }
                .confirmationDialog("关闭会话？", isPresented: Binding(get: { pendingKill != nil }, set: { if !$0 { pendingKill = nil } }),
                                    titleVisibility: .visible, presenting: pendingKill) { session in
                    Button("关闭会话", role: .destructive) { Task { await kill(session) } }
                } message: { session in
                    let base = "将终止「\(session.title)」及其整棵进程树。"
                    Text(hub.link(session.computerId)?.endWarning(base, for: session.scheduleTarget) ?? base)
                }
                .tabSchedulesSheet($scheduling, hub: hub)
                .sheet(item: $launching) { target in launchSheet(target) }
                .alert("没能完成", isPresented: Binding(get: { problem != nil }, set: { if !$0 { problem = nil } })) {
                    Button("好") {}
                } message: {
                    Text(problem ?? "")
                }
        }
        .onChange(of: router.pending, initial: true) { _, _ in consumeRoute() }
        .onChange(of: router.composing, initial: true) { _, asked in
            guard asked else { return }
            router.composing = false
            showNew = true
        }
    }

    // MARK: - 数据

    private var multi: Bool { hub.links.count > 1 }

    private var groups: [MirrorGroup] {
        hub.links.flatMap { link in
            cards(link).map { group in
                var tagged = group
                tagged.computerId = link.id
                return tagged
            }
        }
    }

    /// 镜像还没拉到 / 电脑离线时，用离线同步记下的上次卡片。
    private func cards(_ link: ComputerLink) -> [MirrorGroup] {
        let live = link.mirror
        if live?.loaded != true || (!link.status.isOnline && live?.state.isEmpty != false),
           let offline = OfflineSync.shared.mirror(for: link.id) {
            return offline.mirrorGroups
        }
        return live?.homeGroups ?? []
    }

    private var selectedLayout: MirrorGroup? { layoutId.flatMap { id in groups.first { $0.id == id } } }

    private func index(_ link: ComputerLink) -> OrchestrationIndex {
        orchestration.index(for: link.id, cards: orchestrationCards(cards(link).flatMap(\.cards), chats: link.chats?.chats ?? []))
    }

    private var scope: WorkspaceScope? { WorkspaceScope(raw: scopeRaw) }

    /// 选中的工作空间；它所在的电脑还没连上、或它已经不在了时为 nil（先照常显示全部，选择留着）。
    private var scopedWorkspace: Workspace? { scope.flatMap { hub.workspace($0) } }

    private var home: SessionHome {
        let scoped = scope.flatMap { scope in scopedWorkspace.map { (scope.computerId, $0) } }
        let sources = hub.links.compactMap { link -> SessionHome.Source? in
            let source = hub.homeSource(link, cards: cards(link).flatMap(\.cards), orchestration: index(link))
            guard let (computerId, workspace) = scoped else { return source }
            return link.id == computerId ? source.scoped(to: workspace) : nil
        }
        return SessionHome.build(sources, local: scoped == nil ? local.chats.listItems : [], book: marks.book,
                                 only: selectedLayout.map { Set($0.cards.map(\.sessionId)) })
    }

    // MARK: - 列表

    private func list(_ home: SessionHome) -> some View {
        List {
            if let workspace = scopedWorkspace {
                Text([workspace.trimmedPath.map(abbreviatePath), "\(workspace.projects.count) 个项目"]
                    .compactMap { $0 }.joined(separator: " · "))
                    .font(.footnote).foregroundStyle(.secondary).lineLimit(1).truncationMode(.middle)
                    .flatRow()
            }
            ForEach(hub.links) { link in
                if let issue = link.issue {
                    LinkIssueRow(name: hub.name(link.id), message: issue.message, symbol: issue.symbol).flatRow()
                }
                if MacPrivacyHint.needsHint(link.info) {
                    MacPrivacyHintRow(computerId: link.id, name: hub.name(link.id), info: link.info).flatRow()
                }
            }
            section("需要你", "hand.raised.fill", home.needsYou, tint: .orange)
            if !home.teams.isEmpty {
                Section {
                    ForEach(home.teams) { teamRows($0) }
                } header: {
                    FlatSectionHeader(title: "团队", count: home.teams.count)
                }
            }
            section("进行中", "bolt.fill", home.active, tint: .blue)
            section("做完未看", "envelope.badge", home.unread, tint: .blue)
            section("空闲", "moon.zzz", home.idle)
            if !home.recent.isEmpty {
                Section {
                    ForEach(home.recent) { recentRow($0) }
                    Button { path.append(.history) } label: {
                        HStack {
                            Text("全部历史")
                            Spacer()
                            if let total = scopedHistoryCount { Text("\(total)").monospacedDigit() }
                            Image(systemName: "chevron.right").font(.caption.weight(.semibold))
                        }
                        .font(.subheadline).foregroundStyle(.secondary).contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .flatRow()
                    .accessibilityIdentifier("home-all-history")
                } header: {
                    FlatSectionHeader(title: "更早")
                }
            }
            if let scope, let workspace = scopedWorkspace, !workspace.projects.isEmpty {
                Section {
                    ForEach(workspace.projects) { project in
                        Button { launch(scope, projectId: project.id) } label: {
                            HStack(spacing: 12) {
                                VStack(alignment: .leading, spacing: 2) {
                                    Text(project.displayName).font(.body).lineLimit(1)
                                    Text(abbreviatePath(project.path)).font(.caption).foregroundStyle(.secondary)
                                        .lineLimit(1).truncationMode(.middle)
                                }
                                Spacer(minLength: 8)
                                Image(systemName: "plus")
                                    .font(.system(size: 15, weight: .semibold))
                                    .frame(width: 36, height: 36)
                                    .background(DK.inset, in: Circle())
                            }
                            .padding(.vertical, 3)
                            .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                        .flatRow()
                        .accessibilityHint("在这个项目里新开会话")
                    }
                } header: {
                    FlatSectionHeader(title: "项目", count: workspace.projects.count)
                }
            }
            let hidden = marks.book.hidden(in: groups, now: .now)
            if !hidden.archived.isEmpty || !hidden.snoozed.isEmpty {
                HiddenEntryRow(archived: hidden.archived.count, snoozed: hidden.snoozed.count) { showHidden = true }
                    .flatRow()
            }
        }
        .listStyle(.plain)
        .listSectionSpacing(0)
        .environment(\.defaultMinListHeaderHeight, 0)
        .contentMargins(.bottom, 96, for: .scrollContent)
        .accessibilityIdentifier("sessions-list")
    }

    @ViewBuilder private func section(_ title: String, _ symbol: String, _ items: [HomeSession],
                                      tint: Color = .secondary) -> some View {
        if !items.isEmpty {
            Section {
                ForEach(items) { sessionRow($0) }
            } header: {
                FlatSectionHeader(title: title, count: items.count)
            }
        }
    }

    private func sessionRow(_ session: HomeSession) -> some View {
        Button { open(session) } label: {
            FlatSessionRow(session, computer: computerName(session.computerId), schedules: scheduleCount(session),
                           inWorkspace: scopedWorkspace != nil)
        }
        .buttonStyle(.plain)
        .flatRow()
        .modifier(actions(session))
    }

    private func actions(_ session: HomeSession) -> HomeSessionActions {
        let writable = hub.link(session.computerId)?.canWrite == true
        return HomeSessionActions(session: session, marks: marks,
                                  onKill: writable && session.isTerminal ? { askKill(session) } : nil,
                                  onSwitch: writable && session.isTerminal && session.tool == "claude"
                                      ? { switching = session } : nil,
                                  onDelete: deletion(session),
                                  onSchedule: scheduler(session.computerId, session.scheduleTarget),
                                  schedules: scheduleCount(session))
    }

    private func askKill(_ session: HomeSession) {
        hub.link(session.computerId)?.tabSchedules?.refreshIfDue()
        pendingKill = session
    }

    // MARK: - 定时任务

    private func scheduleCount(_ session: HomeSession) -> Int {
        hub.link(session.computerId)?.activeSchedules(session.scheduleTarget) ?? 0
    }

    private func scheduler(_ computerId: String, _ target: TabScheduleTarget?) -> (() -> Void)? {
        guard let target, hub.link(computerId)?.schedulesSupported == true else { return nil }
        return { scheduling = target }
    }

    private func deletion(_ session: HomeSession) -> (() -> Void)? {
        guard case .local(let item) = session.kind else { return nil }
        return { local.chats.delete(item.id) }
    }

    private func computerName(_ id: String) -> String? {
        if id == LocalChatListItem.computerId { return "本机" }
        return multi ? hub.name(id) : nil
    }

    // MARK: - 团队

    @ViewBuilder private func teamRows(_ team: HomeTeam) -> some View {
        let isOpen = expanded.contains(team.id)
        HStack(spacing: 8) {
            Button { if let leader = team.leader { open(leader) } else { toggle(team.id, in: $expanded) } } label: {
                FlatSessionRow(team, computer: computerName(team.group.computerId),
                               schedules: team.leader.map(scheduleCount) ?? 0)
            }
            .buttonStyle(.plain)
            .accessibilityHint(team.leader == nil ? "展开 worker" : "打开 leader")
            Button { toggle(team.id, in: $expanded) } label: {
                Image(systemName: "chevron.down")
                    .font(.caption.weight(.bold))
                    .foregroundStyle(.secondary)
                    .rotationEffect(.degrees(isOpen ? 0 : -90))
                    .frame(width: 36, height: 44)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel(isOpen ? "收起 worker" : "展开 worker")
        }
        .flatRow()
        .modifier(OptionalActions(actions: team.leader.map(actions)))
        if isOpen {
            ForEach(team.active) { workerRow($0, team: team) }
            let finished = team.finished
            if !finished.isEmpty {
                let shown = showFinished.contains(team.id)
                if shown { ForEach(finished) { workerRow($0, team: team) } }
                Button(shown ? "收起已结束的" : "已结束 \(finished.count) 个") { toggle(team.id, in: $showFinished) }
                    .font(.footnote)
                    .padding(.leading, HomeWorkerRow.indent)
                    .flatRow()
            }
        }
    }

    @ViewBuilder private func workerRow(_ worker: OrchestrationWorker, team: HomeTeam) -> some View {
        let computerId = team.group.computerId
        let unread = worker.card.map { marks.isUnread(computerId, $0.sessionId) } ?? false
        if let card = worker.card {
            let target = card.scheduleTarget(computerId: computerId)
            let count = hub.link(computerId)?.activeSchedules(target) ?? 0
            Button { path.append(Route(card, computerId: computerId)) } label: {
                HomeWorkerRow(worker: worker, title: team.title(of: worker), unread: unread, schedules: count)
            }
            .tint(.primary)
            .flatRow()
            .contextMenu { TabScheduleMenuItem(count: count, action: scheduler(computerId, target)) }
        } else {
            HomeWorkerRow(worker: worker, title: team.title(of: worker), unread: false).opacity(0.6).flatRow()
        }
    }

    private func toggle(_ id: String, in set: Binding<Set<String>>) {
        withAnimation(.snappy) {
            if set.wrappedValue.remove(id) == nil { set.wrappedValue.insert(id) }
        }
    }

    // MARK: - 最近

    @ViewBuilder private func recentRow(_ item: HomeRecent) -> some View {
        switch item {
        case .session(let row):
            Button { resume(row) } label: {
                FlatSessionRow(row, computer: computerName(row.computerId), busy: resuming == item.id,
                               favorite: FavoriteStore.shared.isFavorite(row), inWorkspace: scopedWorkspace != nil)
            }
            .buttonStyle(.plain)
            .flatRow()
            .disabled(resuming != nil)
            .favoriteActions(row)
        case .chat(let entry, let computerId):
            Button { resumeChat(entry, computerId: computerId) } label: {
                FlatSessionRow(entry, computer: computerName(computerId), busy: resuming == item.id)
            }
            .buttonStyle(.plain)
            .flatRow()
            .disabled(resuming != nil || hub.link(computerId)?.canWrite != true)
        }
    }

    // MARK: - 打开

    private func open(_ session: HomeSession) {
        switch session.kind {
        case .card(let card): path.append(Route(card, computerId: session.computerId))
        case .chat(let chat):
            path.append(.chat(ChatRoute(chatId: chat.chatId, title: chat.displayTitle, engineId: chat.engineId,
                                        computerId: session.computerId)))
        case .local(let item):
            path.append(.chat(ChatRoute(chatId: item.id, title: item.title, engineId: "local",
                                        computerId: LocalChatListItem.computerId)))
        }
    }

    private func resume(_ row: SessionRow) {
        if let card = row.live { return path.append(Route(card, computerId: row.computerId)) }
        guard resuming == nil else { return }
        resuming = row.id
        Task {
            defer { resuming = nil }
            do { path.append(.terminal(try await hub.resume(row))) } catch is CancellationError {} catch { problem = error.localizedDescription }
        }
    }

    private func resumeChat(_ entry: AcpHistoryEntry, computerId: String) {
        guard resuming == nil else { return }
        guard let chats = hub.link(computerId)?.chats else { return problem = "这台电脑现在不在线。" }
        resuming = computerId + "|" + entry.acpSessionId
        Task {
            defer { resuming = nil }
            do {
                let route = try await chats.create(engineId: entry.engineId, cwd: entry.cwd, resume: entry.acpSessionId)
                path.append(.chat(ChatRoute(chatId: route.chatId, title: entry.title, engineId: entry.engineId,
                                            computerId: computerId)))
            } catch {
                problem = error.localizedDescription
            }
        }
    }

    private func kill(_ session: HomeSession) async {
        problem = await hub.kill(session)
    }

    private func consumeRoute() {
        guard let target = router.take(for: .sessions) else { return }
        switch target {
        case .chatList: path = []
        case .chat(let route): path = [.chat(route)]
        case .terminal(let route): path = [.terminal(route)]
        case .resume(let entry, let computerId):
            path = []
            resumeChat(entry, computerId: computerId)
        case .project(let computerId, let workspaceId, let projectId):
            path = []
            launch(WorkspaceScope(computerId: computerId, workspaceId: workspaceId), projectId: projectId)
        case .contact: break
        }
    }

    // MARK: - 新开终端

    /// 打开启动面板。projectId 为空 = 在工作空间本身的目录里启动。
    private func launch(_ scope: WorkspaceScope, projectId: String = "") {
        guard let workspace = hub.workspace(scope) else { return }
        if projectId.isEmpty {
            launching = LaunchTarget(computerId: scope.computerId, workspace: workspace)
        } else if let project = workspace.projects.first(where: { $0.id == projectId }) {
            launching = LaunchTarget(computerId: scope.computerId, workspace: workspace, project: project)
        }
    }

    @ViewBuilder private func launchSheet(_ target: LaunchTarget) -> some View {
        if let link = hub.link(target.computerId), let workspaces = link.workspaces, let mirror = link.mirror {
            let live = Dictionary(grouping: mirror.liveCards.filter { $0.projectPath?.isEmpty == false }) {
                normalizeProjectPath($0.projectPath ?? "")
            }
            LaunchSheet(target: target, records: { workspaces.resumable(for: $0) },
                        running: { t in t.request.flatMap { live[normalizeProjectPath($0.cwd)] } ?? [] },
                        previews: mirror.previews, canWrite: link.canWrite,
                        onOpen: { card in
                            launching = nil
                            path.append(Route(card, computerId: link.id))
                        }, loadProfiles: { (try? await link.api?.launchProfiles()) ?? [] }) { chosen, tool, resumeId in
                let request = try await chosen.requireRequest(tool, resumeId: resumeId, api: link.api)
                let id = try await mirror.launch(request, tool: tool, resumeId: resumeId)
                launching = nil
                path.append(.terminal(TerminalRoute(sessionId: id, title: request.title, computerId: link.id)))
            }
        }
    }

    // MARK: - 页面

    @ViewBuilder private func destination(_ route: Route) -> some View {
        switch route {
        case .terminal(let route):
            let link = link(forTerminal: route)
            TerminalDestination(link: link, sessionId: route.sessionId, title: route.title, meta: route.meta,
                                onReplaced: { next in replace(route, with: next, link: link) })
                .toolbar { leaderButton(of: route.sessionId, link: link) }
        case .chat(let route):
            if LocalEnvironment.isLocal(route) {
                LocalChatScreen(chatId: route.chatId, env: local) { path.removeAll { $0 == .chat(route) } }
            } else if let link = link(forChat: route), let chats = link.chats {
                ChatScreen(route: route, service: chats.service, canWrite: link.canWrite,
                           desktopTabExists: link.hasDesktopChatTab(route.chatId))
            } else {
                ProgressView()
            }
        case .history:
            SessionHistoryView(hub: hub, items: historyItems, workspaces: historyScopes,
                               initialWorkspace: scopedWorkspace == nil ? nil : scope?.workspaceId,
                               resuming: resuming, onOpen: openHistory)
        }
    }

    private var historyItems: [SessionHistoryItem] {
        SessionHome.history(hub.links.map { hub.homeSource($0, cards: cards($0).flatMap(\.cards)) },
                            local: local.chats.listItems, book: marks.book)
    }

    private func openHistory(_ item: SessionHistoryItem) {
        switch item {
        case .session(let row): resume(row)
        case .open(let session): open(session)
        case .chat(let entry, let computerId): resumeChat(entry, computerId: computerId)
        }
    }

    /// 切换配置后会话 id 变了：原地换成新会话，返回时还是回到原来那一层。
    private func replace(_ route: TerminalRoute, with sessionId: String, link: ComputerLink?) {
        let next = TerminalRoute(sessionId: sessionId, title: route.title, computerId: route.computerId, meta: route.meta)
        if let at = path.lastIndex(of: .terminal(route)) { path[at] = .terminal(next) }
        Task { await link?.mirror?.refresh() }
    }

    private var historyScopes: [SessionHistoryView.Scope] {
        hub.links.flatMap { link in
            (link.workspaces?.workspaces ?? []).filter { !$0.projects.isEmpty || $0.trimmedPath != nil }
                .map { SessionHistoryView.Scope(computerId: link.id, workspace: $0) }
        }
    }

    /// 在 worker 的终端里：一键回到派活的 leader。
    @ToolbarContentBuilder private func leaderButton(of sessionId: String, link: ComputerLink?) -> some ToolbarContent {
        if let link, let leader = index(link).masterOfWorker[sessionId] {
            ToolbarItem(placement: .topBarTrailing) {
                Button {
                    let route = Route(leader, computerId: link.id)
                    // 从 leader 进来的就退回去，不再叠一层
                    if let at = path.lastIndex(of: route) { path.removeSubrange((at + 1)...) } else { path = [route] }
                } label: {
                    Image(systemName: "crown.fill").foregroundStyle(.purple)
                }
                .accessibilityLabel("回到 leader：\(leader.displayTitle)")
                .accessibilityIdentifier("open-leader")
            }
        }
    }

    private func link(forTerminal route: TerminalRoute) -> ComputerLink? {
        if !route.computerId.isEmpty { return hub.link(route.computerId) }
        return hub.links.first { cards($0).contains { $0.cards.contains { $0.sessionId == route.sessionId } } }
            ?? hub.links.first(where: \.status.isOnline)
    }

    private func link(forChat route: ChatRoute) -> ComputerLink? {
        if !route.computerId.isEmpty { return hub.link(route.computerId) }
        return hub.links.first { $0.chats?.chats.contains { $0.chatId == route.chatId } == true }
            ?? hub.links.first { $0.status.isOnline && !$0.chatsUnsupported }
    }

    // MARK: - 工具栏 / 空态

    @ToolbarContentBuilder private var toolbar: some ToolbarContent {
        ToolbarItem(placement: .topBarTrailing) {
            let layouts = groups.filter { $0.layoutId != nil }
            if !layouts.isEmpty {
                Menu {
                    Picker("桌面布局", selection: $layoutId) {
                        Text("全部布局").tag(String?.none)
                        ForEach(layouts) { group in
                            Text([multi ? hub.name(group.computerId) : nil, group.title].compactMap { $0 }
                                .joined(separator: " · ")).tag(Optional(group.id))
                        }
                    }
                } label: {
                    Image(systemName: selectedLayout == nil
                          ? "line.3.horizontal.decrease" : "line.3.horizontal.decrease.circle.fill")
                }
                .accessibilityLabel("按桌面布局筛选")
                .accessibilityIdentifier("home-filter")
            }
        }
        ToolbarItem(placement: .topBarTrailing) {
            Button { router.page = .search } label: { Image(systemName: "magnifyingglass") }
                .accessibilityLabel("搜索")
                .accessibilityIdentifier("home-search")
        }
    }

    /// 右下角「新会话」：Agent 对话，或者开终端（只看一个工作空间时直接在它里面开）。
    private var fab: some View {
        NewSessionFab {
            Button("新建 Agent 对话", systemImage: "bubble.left.and.text.bubble.right") { showNew = true }
            if let scope, let workspace = scopedWorkspace {
                Button("在「\(workspace.displayName)」开终端", systemImage: "apple.terminal") { launch(scope) }
            } else {
                Menu("开终端", systemImage: "apple.terminal") {
                    WorkspaceMenuItems(groups: hub.workspaceChoiceGroups, selected: nil) { launch($0) }
                }
            }
        }
        .padding(.trailing, 20)
        .padding(.bottom, 20)
    }

    /// 只看一个工作空间时，它一共有多少条会话历史。
    private var scopedHistoryCount: Int? {
        guard let scope, let workspace = scopedWorkspace, let link = hub.link(scope.computerId) else { return nil }
        return hub.sessionRows(link).filter { WorkspaceHome.belongs($0, to: workspace) }.count
    }

    @ViewBuilder private func emptyState(_ home: SessionHome) -> some View {
        if home.isEmpty {
            let loading = hub.links.contains { $0.status == .connecting || ($0.status.isOnline && $0.mirror?.loaded != true) }
            if loading {
                ProgressView()
            } else if selectedLayout != nil {
                ContentUnavailableView("这个布局里没有在跑的会话", systemImage: "rectangle.split.2x2")
            } else if let workspace = scopedWorkspace {
                ContentUnavailableView {
                    Label("「\(workspace.displayName)」里还没有会话", systemImage: "folder")
                } actions: {
                    Button("看全部工作空间") { scopeRaw = "" }
                }
            } else if !hub.links.isEmpty, !hub.links.contains(where: \.status.isOnline) {
                ContentUnavailableView("电脑不在线", systemImage: "wifi.slash", description: Text("连上后会话会自动出现"))
            } else {
                ContentUnavailableView("还没有会话", systemImage: "bubble.left.and.text.bubble.right",
                                       description: Text("点右上角新建，或到「工作空间」里启动一个"))
            }
        }
    }

    #if DEBUG
    /// 调试：`-openTabSchedules <会话 id>` 等会话出现后打开它的定时任务（截图用）；`-confirmKill <会话 id>` 弹出关闭确认。
    private func openSchedulesForDebug() async {
        let open = UserDefaults.standard.string(forKey: "openTabSchedules")
        let kill = UserDefaults.standard.string(forKey: "confirmKill")
        guard let id = open ?? kill else { return }
        for _ in 0..<60 {
            if hub.links.contains(where: \.schedulesSupported), let link = hub.links.first,
               let card = link.mirror?.state.groups.flatMap(\.cards).first(where: { $0.sessionId == id }) {
                if open != nil {
                    scheduling = card.scheduleTarget(computerId: link.id)
                } else {
                    pendingKill = HomeSession(computerId: link.id, kind: .card(card), title: card.displayTitle, state: .idle)
                }
                return
            }
            try? await Task.sleep(for: .milliseconds(500))
        }
    }
    #endif

    /// 调试：`-openSession` / `-openChat` / `-openLocalChat` 启动后直接进入。
    private static func debugPath() -> [Route] {
        let defaults = UserDefaults.standard
        if let id = defaults.string(forKey: "openSession") {
            return [.terminal(TerminalRoute(sessionId: id, title: defaults.string(forKey: "openSessionTitle") ?? "调试会话"))]
        }
        if let id = defaults.string(forKey: "openChat") {
            return [.chat(ChatRoute(chatId: id, title: "调试对话", engineId: "claude"))]
        }
        #if DEBUG
        if let route = LocalEnvironment.debugRoute() { return [.chat(route)] }
        #endif
        return []
    }
}

private struct OptionalActions: ViewModifier {
    let actions: HomeSessionActions?

    func body(content: Content) -> some View {
        if let actions { content.modifier(actions) } else { content }
    }
}

private extension View {
    /// 平铺列表的一行：不要分隔线，左右留 20。
    func flatRow() -> some View {
        listRowSeparator(.hidden)
            .listRowInsets(EdgeInsets(top: 2, leading: 20, bottom: 2, trailing: 20))
    }
}
