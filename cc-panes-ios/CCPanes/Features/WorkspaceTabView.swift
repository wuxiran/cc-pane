import SwiftUI

/// 「工作区」tab 本栏导航：终端页、某个工作空间、全部历史（可限定到一个工作空间）。
enum WorkspaceRoute: Hashable {
    case terminal(TerminalRoute)
    case workspace(computerId: String, workspaceId: String)
    case history(computerId: String?, workspaceId: String?)
}

/// 「工作区」tab：先回答「我要接着干哪件事」，再回答「我要去哪个工作空间」。
/// 首页 = 筛选框 + 「继续」（最近的会话：标题 / 最近进展 / 状态，点一下续接）+ 工作空间列表（一行一个，
/// 默认按最近使用排序）。点工作空间进去才看它的会话与项目；「全部历史」按天分组、可按工作空间筛选。
/// 启动仍走原来的启动 sheet / 一键启动，启动在项目所在的电脑上。
struct WorkspaceTabView: View {
    let hub: ConnectionHub
    @Environment(HomeRouter.self) private var router
    @Environment(SessionMarks.self) private var marks
    /// iPad 三栏：启动 / 打开的会话交给右侧窗格组（nil = iPhone 原有导航）。
    @Environment(\.deckOpener) private var opener
    @State private var path: [WorkspaceRoute] = []
    @State private var launching: LaunchTarget?
    @State private var quickError: String?
    @State private var query = ""
    @State private var resuming: String?
    @State private var scheduling: TabScheduleTarget?
    @AppStorage("workspaceSort") private var sortRaw = WorkspaceSort.recent.rawValue

    static let continueLimit = 4
    static let searchLimit = 12

    private var sort: WorkspaceSort { WorkspaceSort(rawValue: sortRaw) ?? .recent }

    var body: some View {
        NavigationStack(path: $path) {
            home
                .overlay { emptyState }
                .refreshable { await hub.refreshAll() }
                .navigationTitle(BuildTarget.isPad ? "工作区" : "工作空间")
                .searchable(text: $query, placement: .navigationBarDrawer(displayMode: .always),
                            prompt: "找工作空间、项目或会话")
                .homeTabChrome()
                .navigationDestination(for: WorkspaceRoute.self) { destination($0) }
                .sheet(item: $launching) { target in launchSheet(target) }
                .tabSchedulesSheet($scheduling, hub: hub)
                .alert("没能打开", isPresented: Binding(get: { quickError != nil }, set: { if !$0 { quickError = nil } })) {
                    Button("好") {}
                } message: {
                    Text(quickError ?? "")
                }
                .onChange(of: hub.links.map { $0.workspaces?.loaded ?? false }, initial: true) { _, _ in debugLaunch() }
        }
        .onChange(of: router.pending, initial: true) { _, _ in consumeRoute() }
        .deckForwarding($path) { route in
            if case .terminal(let terminal) = route { return DeckItem(terminal: terminal) }
            return nil
        }
    }

    @ViewBuilder private func destination(_ route: WorkspaceRoute) -> some View {
        switch route {
        case .terminal(let terminal):
            if let link = hub.link(terminal.computerId), let api = link.api {
                // 带上路由里的会话信息（镜像卡打开时有 CLI / 续接 id / 目录）：「更早的对话」、收藏都要用
                TerminalScreen(sessionId: terminal.sessionId, title: terminal.title, api: api, canWrite: link.canWrite,
                               meta: terminal.meta, computerId: link.id)
            } else {
                ProgressView()
            }
        case .workspace(let computerId, let workspaceId):
            if let link = hub.link(computerId),
               let workspace = link.workspaces?.workspaces.first(where: { $0.id == workspaceId }) {
                workspaceDetail(link, workspace)
            } else {
                ContentUnavailableView("这个工作空间不在了", systemImage: "folder.badge.questionmark")
            }
        case .history(let computerId, let workspaceId):
            SessionHistoryView(hub: hub, items: historyItems, favorites: favoriteRows,
                               workspaces: historyWorkspaces(computerId),
                               initialWorkspace: workspaceId, resuming: resuming, onOpen: openHistory)
        }
    }

    private func push(_ route: TerminalRoute) {
        if let opener { opener.open(DeckItem(terminal: route)) } else { path.append(.terminal(route)) }
    }

    private var multi: Bool { hub.links.count > 1 }

    @ViewBuilder private func launchSheet(_ target: LaunchTarget) -> some View {
        if let link = hub.link(target.computerId), let workspaces = link.workspaces, let mirror = link.mirror {
            let live = sessions(link)
            LaunchSheet(target: target, records: { workspaces.resumable(for: $0) },
                        running: { t in t.request.flatMap { live[normalizeProjectPath($0.cwd)] } ?? [] },
                        previews: mirror.previews, canWrite: link.canWrite,
                        onOpen: { card in
                            launching = nil
                            openCard(card, computerId: link.id)
                        }, loadProfiles: { (try? await link.api?.launchProfiles()) ?? [] }) { chosen, tool, resumeId in
                let request = try await chosen.requireRequest(tool, resumeId: resumeId, api: link.api)
                let id = try await mirror.launch(request, tool: tool, resumeId: resumeId)
                launching = nil
                push(TerminalRoute(sessionId: id, title: request.title, computerId: link.id))
            }
        }
    }

    /// 桌面布局里的 Agent 对话：iPad 进窗格，iPhone 去「对话」tab 打开同一个 chatId；终端卡进终端页。
    private func openCard(_ card: MirrorCard, computerId: String) {
        if let route = card.chatRoute(computerId: computerId) {
            if let opener { opener.open(DeckItem(chat: route)) } else { router.open(.chat(route)) }
        } else {
            push(card.terminalRoute(computerId: computerId))
        }
    }

    private func consumeRoute() {
        guard case .project(let computerId, let workspaceId, let projectId)? = router.take(for: .workspace),
              let ws = hub.link(computerId)?.workspaces?.workspaces.first(where: { $0.id == workspaceId }) else { return }
        path = [.workspace(computerId: computerId, workspaceId: workspaceId)]
        // 没带项目 = 在工作空间本身的目录里启动
        if projectId.isEmpty {
            launching = LaunchTarget(computerId: computerId, workspace: ws)
        } else if let project = ws.projects.first(where: { $0.id == projectId }) {
            launching = LaunchTarget(computerId: computerId, workspace: ws, project: project)
        }
    }

    // MARK: - Derived

    /// 规范化项目路径 → 该项目在这台电脑上的活会话卡（电脑布局 + 手机远程 + 孤儿）。
    private func sessions(_ link: ComputerLink) -> [String: [MirrorCard]] {
        var map: [String: [MirrorCard]] = [:]
        for card in cards(link) {
            guard let path = card.projectPath, !path.isEmpty else { continue }
            map[normalizeProjectPath(path), default: []].append(card)
        }
        return map
    }

    /// 全部活会话卡：镜像卡 + 镜像里不展示的无标签会话（别处开的、安静了一阵的）——
    /// 「还活着吗」必须按这一份判，否则会把在跑的对话认成已结束再续接一份。
    private func cards(_ link: ComputerLink) -> [MirrorCard] {
        link.mirror?.liveCards ?? []
    }

    private func rows(_ link: ComputerLink) -> [SessionRow] { hub.sessionRows(link) }

    /// 全部在线电脑的会话行，按最后活动时间倒序。
    private var allRows: [SessionRow] {
        hub.links.flatMap(rows).sorted { $0.time > $1.time }
    }

    /// 「全部历史」：终端会话 + Agent 对话 + 本机对话。
    private var historyItems: [SessionHistoryItem] {
        SessionHome.history(hub.links.map { hub.homeSource($0, cards: cards($0)) },
                            local: LocalEnvironment.shared.chats.listItems, book: marks.book)
    }

    /// 收藏的对话（收藏顺序）：索引里有的用索引那条，活着的挂上会话卡。
    private var favoriteRows: [SessionRow] {
        let favorites = FavoriteStore.shared.items
        guard !favorites.isEmpty else { return [] }
        var live: [String: [String: MirrorCard]] = [:]
        for link in hub.links {
            live[link.id] = WorkspaceHome.liveCardsByResume(history: link.workspaces?.history ?? [], cards: cards(link))
        }
        return WorkspaceHome.favoriteRows(favorites, rows: allRows, liveByComputer: live)
    }

    private func visibleWorkspaces(_ link: ComputerLink) -> [Workspace] {
        WorkspaceHome.listable(link.workspaces?.workspaces ?? [])
    }

    /// 在工作空间里原地换到另一个：换掉导航栈顶那一层，返回仍回到列表。
    private func switchWorkspace(to scope: WorkspaceScope) {
        let route = WorkspaceRoute.workspace(computerId: scope.computerId, workspaceId: scope.workspaceId)
        if case .workspace? = path.last { path[path.count - 1] = route } else { path.append(route) }
    }

    private func historyWorkspaces(_ computerId: String?) -> [SessionHistoryView.Scope] {
        hub.links.filter { computerId == nil || $0.id == computerId }.flatMap { link in
            visibleWorkspaces(link).map { SessionHistoryView.Scope(computerId: link.id, workspace: $0) }
        }
    }

    // MARK: - Opening a session

    /// 点一条会话：还活着就进去；已结束的在原目录里用原来的 CLI 续接。
    private func open(_ row: SessionRow) {
        if let card = row.live {
            openCard(card, computerId: row.computerId)
            return
        }
        guard resuming == nil else { return }
        resuming = row.id
        Task {
            defer { resuming = nil }
            do { push(try await hub.resume(row)) } catch is CancellationError {} catch { quickError = error.localizedDescription }
        }
    }

    /// 历史里的一条。对话在 iPad 进窗格，在 iPhone 交给「会话」栏打开（和点桌面布局里的对话卡一样）。
    private func openHistory(_ item: SessionHistoryItem) {
        switch item {
        case .session(let row): open(row)
        case .chat(let entry, let computerId): router.open(.resume(entry, computerId: computerId))
        case .open(let session):
            let route: ChatRoute
            switch session.kind {
            case .card(let card): return openCard(card, computerId: session.computerId)
            case .chat(let chat):
                route = ChatRoute(chatId: chat.chatId, title: chat.displayTitle, engineId: chat.engineId,
                                  computerId: session.computerId)
            case .local(let item):
                route = ChatRoute(chatId: item.id, title: item.title, engineId: "local",
                                  computerId: LocalChatListItem.computerId)
            }
            if let opener { opener.open(DeckItem(chat: route)) } else { router.open(.chat(route)) }
        }
    }

    // MARK: - Home

    private var home: some View {
        let q = WorkspaceHome.normalizedQuery(query)
        let all = allRows
        let shown = q.isEmpty ? Array(all.prefix(Self.continueLimit))
                              : Array(all.filter { WorkspaceHome.matches($0, q) }.prefix(Self.searchLimit))
        let favorites = q.isEmpty ? favoriteRows : []
        return List {
            ForEach(hub.links) { link in notice(link) }
            if !favorites.isEmpty {
                Section {
                    ForEach(favorites) { row in sessionButton(row) }
                } header: {
                    HStack {
                        Text("收藏")
                        Text("\(favorites.count)").foregroundStyle(.secondary).monospacedDigit()
                    }
                    .homeSectionHeader()
                }
            }
            if !shown.isEmpty {
                Section {
                    ForEach(shown) { row in sessionButton(row) }
                } header: {
                    HStack {
                        Text(q.isEmpty ? "继续" : "会话")
                        Spacer(minLength: 8)
                        if q.isEmpty {
                            Button("全部历史") { path.append(.history(computerId: nil, workspaceId: nil)) }
                                .font(.subheadline)
                        }
                    }
                    .homeSectionHeader()
                }
            }
            ForEach(hub.links) { link in workspaceList(link, query: q) }
            if !q.isEmpty { ForEach(hub.links) { link in projectHits(link, query: q) } }
        }
        .listStyle(.insetGrouped)
        .listSectionSpacing(14)
        .readableContentWidth()
    }

    @ViewBuilder private func notice(_ link: ComputerLink) -> some View {
        if let issue = link.issue {
            LinkIssueRow(name: hub.name(link.id), message: issue.message, symbol: issue.symbol)
        } else if let error = link.workspaces?.error {
            Label(error, systemImage: "exclamationmark.triangle.fill").foregroundStyle(.red).font(.footnote)
        } else if link.status.isOnline, !link.canWrite {
            Label("只读模式：电脑端未允许远程写入，无法新建或续接会话", systemImage: "lock.fill")
                .font(.footnote).foregroundStyle(.secondary)
        }
    }

    private func sessionButton(_ row: SessionRow, showPlace: Bool = true) -> some View {
        let link = hub.link(row.computerId)
        let target = row.live?.scheduleTarget(computerId: row.computerId)
        let schedules = link?.activeSchedules(target) ?? 0
        let schedule: (() -> Void)? = target != nil && link?.schedulesSupported == true ? { scheduling = target } : nil
        return Button { open(row) } label: {
            SessionRowView(row: row, showPlace: showPlace, computer: multi ? hub.name(row.computerId) : nil,
                           busy: resuming == row.id,
                           unread: row.live.map { hub.marks.isUnread(row.computerId, $0.sessionId) } ?? false,
                           favorite: FavoriteStore.shared.isFavorite(row), schedules: schedules)
        }
        .tint(.primary)
        .disabled(resuming != nil)
        .favoriteActions(row, schedules: schedules, onSchedule: schedule)
    }

    @ViewBuilder private func workspaceList(_ link: ComputerLink, query q: String) -> some View {
        let live = sessions(link)
        let linkRows = rows(link)
        let visible = visibleWorkspaces(link)
        let used = WorkspaceHome.lastUsed(visible, rows: linkRows, history: link.workspaces?.history ?? [])
        let list = WorkspaceHome.ordered(visible, lastUsed: used, sort: sort)
            .filter { WorkspaceHome.matches($0, q) }
        if !list.isEmpty {
            Section {
                ForEach(list) { workspace in
                    if router.unified {
                        // iPhone：点一个工作空间 = 回到「会话」只看它（那里有它的会话、项目和新开入口）
                        Button {
                            UserDefaults.standard.set(WorkspaceScope(computerId: link.id, workspaceId: workspace.id).raw,
                                                      forKey: WorkspaceScope.storageKey)
                            router.tab = .sessions
                        } label: {
                            WorkspaceRowView(workspace: workspace, lastUsed: used[workspace.id],
                                             phases: workspacePhases(workspace, live: live))
                        }
                        .tint(.primary)
                    } else {
                        NavigationLink(value: WorkspaceRoute.workspace(computerId: link.id, workspaceId: workspace.id)) {
                            WorkspaceRowView(workspace: workspace, lastUsed: used[workspace.id],
                                             phases: workspacePhases(workspace, live: live))
                        }
                        .contextMenu { quickItems(LaunchTarget(computerId: link.id, workspace: workspace), canWrite: link.canWrite) }
                    }
                }
            } header: {
                HStack {
                    Text(multi ? hub.name(link.id) : "工作空间")
                    Text("\(list.count)").foregroundStyle(.secondary).monospacedDigit()
                    Spacer(minLength: 8)
                    if q.isEmpty {
                        Picker("排序", selection: $sortRaw) {
                            ForEach(WorkspaceSort.allCases) { Text($0.label).tag($0.rawValue) }
                        }
                        .pickerStyle(.menu)
                        .font(.subheadline)
                        .fixedSize()
                    }
                }
                .homeSectionHeader()
            } footer: {
                let hidden = (link.workspaces?.workspaces ?? []).count - visible.count
                if q.isEmpty, hidden > 0 {
                    Text("另有 \(hidden) 个空工作空间未显示；在电脑端添加项目后出现在这里。")
                }
            }
        }
    }

    /// 筛选时把命中的项目单独列出来，点了直接开启动 sheet（不用先进工作空间）。
    @ViewBuilder private func projectHits(_ link: ComputerLink, query q: String) -> some View {
        let live = sessions(link)
        let hits = visibleWorkspaces(link).flatMap { ws in
            ws.projects.filter { WorkspaceHome.matches($0, q) }.map { (ws, $0) }
        }
        if !hits.isEmpty {
            Section {
                ForEach(hits, id: \.1.id) { workspace, project in
                    projectRow(link, workspace, project, live: live, subtitle: workspace.displayName)
                }
            } header: {
                Text("项目").homeSectionHeader()
            }
        }
    }

    private func workspacePhases(_ workspace: Workspace, live: [String: [MirrorCard]]) -> [SessionPhase] {
        var keys = Set(workspace.projects.map { normalizeProjectPath($0.path) })
        if let path = workspace.trimmedPath { keys.insert(normalizeProjectPath(path)) }
        return keys.flatMap { live[$0] ?? [] }.map(\.phase).filter { $0 != .exited }
    }

    // MARK: - Workspace detail

    private func workspaceDetail(_ link: ComputerLink, _ workspace: Workspace) -> some View {
        let live = sessions(link)
        let target = LaunchTarget(computerId: link.id, workspace: workspace)
        let mine = rows(link).filter { WorkspaceHome.belongs($0, to: workspace) }
        return List {
            Section {
                VStack(alignment: .leading, spacing: 12) {
                    if let path = workspace.trimmedPath {
                        HStack(spacing: 6) {
                            Image(systemName: "folder").font(.caption)
                            Text(abbreviatePath(path)).lineLimit(1).truncationMode(.middle)
                        }
                        .font(.footnote)
                        .foregroundStyle(.secondary)
                        .padding(.horizontal, 4)
                    }
                    Button { launching = target } label: {
                        HStack(spacing: 6) {
                            Image(systemName: "plus")
                            Text("新开会话")
                        }
                        .font(.body.weight(.semibold))
                        .frame(maxWidth: .infinity)
                    }
                    .buttonStyle(.borderedProminent)
                    .buttonBorderShape(.capsule)
                    .controlSize(.large)
                    .disabled(target.request == nil || !link.canWrite)
                    .contextMenu { quickItems(target, canWrite: link.canWrite) }
                    .accessibilityLabel("在这个工作空间新开会话")
                }
                .listRowInsets(EdgeInsets())
                .listRowBackground(Color.clear)
            }
            if !mine.isEmpty {
                Section {
                    ForEach(mine.prefix(Self.continueLimit)) { row in sessionButton(row, showPlace: false) }
                    if mine.count > Self.continueLimit {
                        NavigationLink(value: WorkspaceRoute.history(computerId: link.id, workspaceId: workspace.id)) {
                            HStack {
                                Label("全部历史", systemImage: "clock.arrow.circlepath")
                                Spacer()
                                Text("\(mine.count)").foregroundStyle(.secondary).monospacedDigit()
                            }
                            .font(.subheadline)
                        }
                    }
                } header: {
                    Text("这里的会话").homeSectionHeader()
                }
            }
            if !workspace.projects.isEmpty {
                Section {
                    ForEach(workspace.projects) { project in projectRow(link, workspace, project, live: live) }
                } header: {
                    HStack {
                        Text("项目")
                        Text("\(workspace.projects.count)").foregroundStyle(.secondary).monospacedDigit()
                    }
                    .homeSectionHeader()
                } footer: {
                    Text("点项目看启动选项；点右侧加号直接新开。")
                }
            }
        }
        .listStyle(.insetGrouped)
        .listSectionSpacing(14)
        .readableContentWidth()
        .navigationTitle(workspace.displayName)
        .navigationBarTitleDisplayMode(.large)
        .toolbar {
            let choices = hub.workspaceChoiceGroups
            if choices.contains(where: { $0.choices.count > 1 }) || choices.count > 1 {
                ToolbarItem(placement: .topBarTrailing) {
                    Menu {
                        Section("换到另一个工作空间") {
                            WorkspaceMenuItems(groups: choices,
                                               selected: WorkspaceScope(computerId: link.id, workspaceId: workspace.id),
                                               pick: switchWorkspace)
                        }
                    } label: {
                        Image(systemName: "arrow.left.arrow.right")
                    }
                    .accessibilityLabel("切换工作空间")
                    .accessibilityIdentifier("workspace-switch")
                }
            }
        }
        .refreshable { await hub.refreshAll() }
    }

    private func projectRow(_ link: ComputerLink, _ workspace: Workspace, _ project: WorkspaceProject,
                            live: [String: [MirrorCard]], subtitle: String? = nil) -> some View {
        let target = LaunchTarget(computerId: link.id, workspace: workspace, project: project)
        return Button {
            launching = target
        } label: {
            ProjectRow(project: project, subtitle: subtitle, live: live[normalizeProjectPath(project.path)] ?? [])
        }
        .tint(.primary)
        .overlay(alignment: .trailing) { quickMenu(target, canWrite: link.canWrite) }
        .swipeActions(edge: .leading, allowsFullSwipe: true) {
            if link.canWrite {
                Button { quickLaunch(target, .claude) } label: { Label("Claude", systemImage: "sparkles") }
                    .tint(CLIGlyph.tint("claude"))
            }
        }
        .contextMenu { quickItems(target, canWrite: link.canWrite) }
    }

    private func quickMenu(_ target: LaunchTarget, canWrite: Bool) -> some View {
        Menu {
            quickItems(target, canWrite: canWrite)
        } label: {
            Image(systemName: "plus.circle.fill")
                .font(.system(size: 24))
                .symbolRenderingMode(.hierarchical)
                .foregroundStyle(canWrite ? Color.accentColor : Color.secondary)
                .frame(width: 44, height: 44)
                .contentShape(Rectangle())
        }
        .disabled(!canWrite || target.request == nil)
        .accessibilityLabel("快速启动 \(target.title)")
    }

    @ViewBuilder private func quickItems(_ target: LaunchTarget, canWrite: Bool) -> some View {
        Section("在 \(target.title) 启动") {
            ForEach(CliTool.allCases) { tool in
                Button(LaunchProfileChoice.quickLabel(tool, computerId: target.computerId), systemImage: tool.systemImage) { quickLaunch(target, tool) }
                    .disabled(!canWrite || target.request == nil)
            }
        }
        Button("更多选项…", systemImage: "ellipsis.circle") { launching = target }
    }

    private func quickLaunch(_ target: LaunchTarget, _ tool: CliTool) {
        Task {
            guard let mirror = hub.link(target.computerId)?.mirror else { return }
            do {
                let request = try await target.requireRequest(tool, api: hub.link(target.computerId)?.api)
                let id = try await mirror.launch(request, tool: tool)
                push(TerminalRoute(sessionId: id, title: request.title, computerId: target.computerId))
            } catch APIError.forbidden {
                quickError = "远程只读模式已拦截。可在桌面端开启「允许已登录的远程会话写入」。"
            } catch {
                quickError = error.localizedDescription
            }
        }
    }

    /// 调试：`-launchSheet <项目名>` 打开该项目的启动 sheet（只打开，不启动）；
    /// `-workspaceOpen history|<工作空间名>` 直接落在全部历史 / 某个工作空间里。
    private func debugLaunch() {
        if path.isEmpty, let open = UserDefaults.standard.string(forKey: "workspaceOpen") {
            if open == "history" {
                if hub.links.contains(where: { $0.workspaces?.loaded == true }) {
                    path = [.history(computerId: nil, workspaceId: nil)]
                }
            } else if let link = hub.links.first(where: { $0.workspaces?.workspaces.contains { $0.displayName == open } == true }),
                      let ws = link.workspaces?.workspaces.first(where: { $0.displayName == open }) {
                path = [.workspace(computerId: link.id, workspaceId: ws.id)]
            }
        }
        guard launching == nil, let name = UserDefaults.standard.string(forKey: "launchSheet") else { return }
        for link in hub.links {
            let list = link.workspaces?.workspaces ?? []
            if let ws = list.first(where: { $0.projects.contains { $0.displayName == name } }),
               let project = ws.projects.first(where: { $0.displayName == name }) {
                launching = LaunchTarget(computerId: link.id, workspace: ws, project: project)
                return
            }
        }
    }

    @ViewBuilder private var emptyState: some View {
        let models = hub.links.compactMap(\.workspaces)
        if models.isEmpty || !models.contains(where: \.loaded) {
            if hub.links.contains(where: { $0.status == .connecting || $0.status.isOnline }) { ProgressView() }
        } else if models.allSatisfy({ $0.workspaces.isEmpty && $0.error == nil }) {
            ContentUnavailableView("桌面端还没有工作空间", systemImage: "folder",
                                   description: Text("在电脑端 CC-Panes 新建工作空间并添加项目"))
        } else if !WorkspaceHome.normalizedQuery(query).isEmpty, nothingMatches {
            ContentUnavailableView.search(text: query)
        }
    }

    private var nothingMatches: Bool {
        let q = WorkspaceHome.normalizedQuery(query)
        return !allRows.contains { WorkspaceHome.matches($0, q) }
            && !hub.links.contains { link in visibleWorkspaces(link).contains { WorkspaceHome.matches($0, q) } }
    }
}

extension View {
    /// 会话行的「收藏 / 取消收藏」：左滑 + 长按菜单。没有对话 id（不能续接的 CLI）的行不给。
    /// 在跑的会话菜单里另有「定时任务」（`onSchedule`）。
    @ViewBuilder func favoriteActions(_ row: SessionRow, schedules: Int = 0, onSchedule: (() -> Void)? = nil) -> some View {
        if let favorite = FavoriteConversation(row: row) {
            let on = FavoriteStore.shared.contains(favorite.id)
            swipeActions(edge: .leading, allowsFullSwipe: true) {
                Button { FavoriteStore.shared.toggle(favorite) } label: {
                    Label(on ? "取消收藏" : "收藏", systemImage: on ? "star.slash" : "star")
                }
                .tint(.yellow)
            }
            .contextMenu {
                Button { FavoriteStore.shared.toggle(favorite) } label: {
                    Label(on ? "取消收藏" : "收藏", systemImage: on ? "star.slash" : "star")
                }
                TabScheduleMenuItem(count: schedules, action: onSchedule)
            }
        } else if onSchedule != nil {
            contextMenu { TabScheduleMenuItem(count: schedules, action: onSchedule) }
        } else {
            self
        }
    }

    /// 分节标题：不要系统的全大写与小字，和设计稿的「继续 / 工作空间」同级。
    func homeSectionHeader() -> some View {
        font(.headline).foregroundStyle(.primary).textCase(nil)
    }
}

/// 一条会话：CLI 图标（做完未看的右上角带蓝点，已结束的变淡）+ 标题 + 状态词；
/// 第二行最近进展；第三行位置 · CLI · 环境 · 时间。和首页的会话行同一个样子。
struct SessionRowView: View {
    let row: SessionRow
    var showPlace = true
    var computer: String?
    var busy = false
    var unread = false
    var favorite = false
    var schedules = 0

    var body: some View {
        HStack(alignment: .top, spacing: 12) {
            CLIGlyph(tool: row.entry.cliTool, size: 34)
                .opacity(row.live == nil ? 0.55 : 1)
                .overlay(alignment: .topTrailing) {
                    if unread {
                        UnreadDot(size: 10)
                            .overlay(Circle().strokeBorder(DK.card, lineWidth: 1.5))
                            .offset(x: 3, y: -3)
                    }
                }
            VStack(alignment: .leading, spacing: 3) {
                HStack(spacing: 6) {
                    Text(row.title).font(.body.weight(.semibold)).lineLimit(1)
                    if favorite {
                        Image(systemName: "star.fill").font(.caption2).foregroundStyle(.yellow).accessibilityLabel("已收藏")
                    }
                    TabScheduleMark(count: schedules)
                    Spacer(minLength: 6)
                    if busy { ProgressView().controlSize(.small) } else { status }
                }
                if !row.subtitle.isEmpty {
                    Text(row.subtitle).font(.footnote).foregroundStyle(.secondary).lineLimit(1)
                }
                Text(([computer ?? ""] + [WorkspaceHome.meta(row, showPlace: showPlace)]).filter { !$0.isEmpty }
                    .joined(separator: " · "))
                    .font(.caption).foregroundStyle(.secondary).lineLimit(1)
            }
        }
        .padding(.vertical, 2)
        .frame(maxWidth: .infinity, alignment: .leading)
        .contentShape(Rectangle())
        .accessibilityElement(children: .combine)
    }

    /// 行尾状态词：等你回复用实底，其余只是有颜色的字；已结束的是灰字。
    @ViewBuilder private var status: some View {
        let text = WorkspaceHome.statusText(row)
        if row.phase == .waiting {
            Text(text)
                .font(.caption.weight(.bold))
                .foregroundStyle(.white)
                .padding(.horizontal, 8)
                .padding(.vertical, 3)
                .background(.orange, in: Capsule())
                .fixedSize()
        } else {
            Text(text).font(.footnote.weight(.medium))
                .foregroundStyle(row.phase.map(\.color) ?? Color.secondary).fixedSize()
        }
    }
}

/// 工作空间行：首字母方块 + 名称 / 项目数 · 最近使用 + 活会话数。
private struct WorkspaceRowView: View {
    let workspace: Workspace
    let lastUsed: Int64?
    let phases: [SessionPhase]

    var body: some View {
        HStack(spacing: 12) {
            ProjectMonogram(name: workspace.displayName, size: 36)
            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 6) {
                    Text(workspace.displayName).font(.body.weight(.semibold)).lineLimit(1)
                        .foregroundStyle(workspace.isHidden ? Color.secondary : Color.primary)
                    if workspace.isPinned {
                        Image(systemName: "pin.fill").font(.caption2).foregroundStyle(.orange).accessibilityLabel("已置顶")
                    }
                }
                Text(subtitle).font(.footnote).foregroundStyle(.secondary).lineLimit(1)
            }
            Spacer(minLength: 6)
            if let top = phases.max() {
                Text(WorkspaceHome.liveSummary(phases))
                    .font(.footnote.monospacedDigit())
                    .foregroundStyle(top.color)
            }
        }
        .padding(.vertical, 2)
    }

    private var subtitle: String {
        let used = lastUsed.flatMap { shortRelative(dateFromMillis($0)) }
        return ["\(workspace.projects.count) 个项目", used ?? "还没用过"].joined(separator: " · ")
    }
}

/// 项目行：首字母方块 + 名称 / 路径 + 活会话状态。右侧留给「+」快速启动按钮。
private struct ProjectRow: View {
    let project: WorkspaceProject
    /// 非 nil 时代替路径显示（筛选结果里用工作空间名）。
    var subtitle: String?
    let live: [MirrorCard]

    var body: some View {
        HStack(spacing: 12) {
            ProjectMonogram(name: project.displayName)
            VStack(alignment: .leading, spacing: 2) {
                Text(project.displayName).font(.body.weight(.medium)).lineLimit(1)
                Text(subtitle ?? abbreviatePath(project.path)).font(.caption).foregroundStyle(.secondary)
                    .lineLimit(1).truncationMode(.middle)
            }
            Spacer(minLength: 6)
            if let top = live.map(\.phase).max() {
                HStack(spacing: 4) {
                    PhaseDot(phase: top, size: 7)
                    Text(live.count > 1 ? "\(live.count)" : top.label).monospacedDigit()
                }
                .font(.caption.weight(.semibold))
                .foregroundStyle(top.color)
                .accessibilityLabel("\(live.count) 个会话，\(top.label)")
            }
            Color.clear.frame(width: 36, height: 1) // 「+」按钮占位
        }
        .padding(.vertical, 2)
    }
}

/// 项目首字母方块：颜色由名称稳定散列。
struct ProjectMonogram: View {
    let name: String
    var size: CGFloat = 34

    var body: some View {
        Text(String(name.first.map { String($0).uppercased() } ?? "?"))
            .font(.system(size: size * 0.44, weight: .bold, design: .rounded))
            .foregroundStyle(color)
            .frame(width: size, height: size)
            .background(color.opacity(0.15), in: RoundedRectangle(cornerRadius: size * 0.28, style: .continuous))
            .accessibilityHidden(true)
    }

    private var color: Color {
        let palette: [Color] = [.blue, .purple, .pink, .orange, .teal, .indigo, .green, .cyan, .mint, .brown]
        let hash = name.unicodeScalars.reduce(UInt32(5381)) { ($0 &* 33) &+ $1.value }
        return palette[Int(hash % UInt32(palette.count))]
    }
}
